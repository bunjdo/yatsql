use sqlparser::ast::{
    BinaryOperator, Expr, ObjectNamePart, Select, SelectItem, SetExpr, Statement, TableFactor,
    Value,
};
use sqlparser::dialect::Dialect;
use sqlparser::keywords::Keyword;
use sqlparser::parser::Parser;

use crate::engines::filter::{ComparisonOperator, FilterCondition, FilterEngine};
use crate::engines::group_by::{AggregateFunction, GroupByEngine};
use crate::engines::join::JoinEngine;
use crate::engines::limit::LimitEngine;
use crate::engines::order_by::{OrderByEngine, SortDirection};
use crate::engines::output_writer::OutputWriter;
use crate::engines::projection::ProjectionEngine;
use crate::engines::scan::ScanEngine;
use crate::engines::QueryEngine;
use crate::error::YatSqlError;
use crate::parsers::delimited::DelimitedFileParser;
use crate::types::FileFormat;

/// Custom SQL dialect that allows file paths as identifiers (contains '/', '.', etc.).
#[derive(Debug)]
struct YatSqlDialect;

const RESERVED_FOR_TABLE_ALIAS_YATSQL: &[Keyword] = &[Keyword::USE, Keyword::LIMIT, Keyword::ORDER, Keyword::GROUP, Keyword::HAVING];

impl Dialect for YatSqlDialect {
    fn is_delimited_identifier_start(&self, ch: char) -> bool {
        ch == '"' || ch == '`'
    }

    fn is_identifier_start(&self, ch: char) -> bool {
        ch.is_alphabetic() || ch == '_' || ch == '/' || ch == '#' || ch == '@' || ch == '.'
    }

    fn is_identifier_part(&self, ch: char) -> bool {
        ch.is_alphabetic()
            || ch.is_ascii_digit()
            || ch == '@'
            || ch == '$'
            || ch == '#'
            || ch == '_'
            || ch == '.'
            || ch == '-'
            || ch == '/'
            || ch == '\\'
    }

    fn is_table_factor_alias(
        &self,
        explicit: bool,
        kw: &Keyword,
        _parser: &mut Parser,
    ) -> bool {
        explicit
            || (!sqlparser::keywords::RESERVED_FOR_TABLE_ALIAS.contains(kw)
                && !RESERVED_FOR_TABLE_ALIAS_YATSQL.contains(kw))
    }

    fn supports_table_hints(&self) -> bool {
        true
    }
}

/// Supported operations extracted from a SQL SELECT.
pub struct QueryPlan {
    pub table_path: String,
    pub table_alias: String,
    pub file_format: FileFormat,
    pub has_headers: bool,
    pub select_columns: Vec<SelectColumn>,
    pub filter_condition: Option<FilterCondition>,
    pub group_by_columns: Vec<String>,
    pub aggregates: Vec<(AggregateFunction, String)>,
    pub join: Option<JoinPlan>,
    pub order_by_columns: Vec<OrderByColumn>,
    pub output_path: Option<String>,
    pub limit: Option<u64>,
}

#[derive(Debug, Clone)]
pub struct JoinPlan {
    pub right_table_path: String,
    pub right_file_format: FileFormat,
    pub left_key: String,
    pub right_key: String,
}

#[derive(Debug, Clone)]
pub struct OrderByColumn {
    pub column_name: String,
    pub column_index: usize, // resolved later
    pub direction: SortDirection,
}

#[derive(Debug, Clone)]
pub enum SelectColumn {
    All,
    Named {
        name: String,
        table_alias: Option<String>,
    },
    Function,
}

/// Parse a SQL string and produce a QueryPlan.
pub fn parse_sql_to_plan(sql: &str) -> Result<QueryPlan, YatSqlError> {
    let (sql_after_into, into_path) = extract_into_from_sql(sql);
    let (sql_clean, has_headers) = extract_with_clause(&sql_after_into);

    let dialect = YatSqlDialect {};
    let statements = Parser::parse_sql(&dialect, &sql_clean)
        .map_err(|error| YatSqlError::ParseError(error.to_string()))?;

    if statements.is_empty() {
        return Err(YatSqlError::ParseError("Empty SQL statement".to_string()));
    }
    if statements.len() > 1 {
        return Err(YatSqlError::ParseError("Multiple SQL statements are not supported".to_string()));
    }

    match &statements[0] {
        Statement::Query(query) => {
            let mut plan = extract_query_plan(query)?;
            plan.output_path = into_path;
            plan.has_headers = has_headers;
            Ok(plan)
        }
        _ => Err(YatSqlError::ParseError("Only SELECT statements are supported".to_string())),
    }
}

fn extract_with_clause(sql: &str) -> (String, bool) {
    let upper = sql.to_uppercase();
    if let Some(with_pos) = upper.find(" WITH (") {
        let end_pos = sql[with_pos..].find(')').map(|p| with_pos + p + 1).unwrap_or(sql.len());
        let with_section = &sql[with_pos + 6..end_pos - 1];
        let has_headers = !with_section.to_uppercase().contains("HAS_HEADERS = FALSE");
        let cleaned = format!("{} {}", &sql[..with_pos], &sql[end_pos..]);
        (cleaned.trim().to_string(), has_headers)
    } else {
        (sql.to_string(), true)
    }
}

fn extract_query_plan(query: &sqlparser::ast::Query) -> Result<QueryPlan, YatSqlError> {
    let select = match query.body.as_ref() {
        SetExpr::Select(select) => select,
        _ => {
            return Err(YatSqlError::ParseError(
                "Only SELECT statements are supported".to_string(),
            ))
        }
    };

    let (table_path, table_alias) = extract_from_clause(select)?;
    let file_format = FileFormat::from_path(&table_path);
    let select_columns = extract_select_columns(select, &table_alias)?;
    let filter_condition = if let Some(ref selection) = select.selection {
        Some(parse_where_clause(selection)?)
    } else {
        None
    };

    let (group_by_columns, aggregates) = extract_group_by_and_aggregates(select, &select_columns)?;

    let join = extract_join(select, &table_alias)?;

    let limit = query.limit_clause.as_ref().and_then(|limit_clause| {
        match limit_clause {
            sqlparser::ast::LimitClause::LimitOffset { limit, .. } => {
                limit.as_ref().and_then(extract_limit_value)
            }
            sqlparser::ast::LimitClause::OffsetCommaLimit { limit, .. } => {
                Some(extract_limit_value(limit)).flatten()
            }
        }
    });

    let order_by_columns = extract_order_by(query)?;

    Ok(QueryPlan {
        table_path,
        table_alias,
        file_format,
        has_headers: true,
        select_columns,
        filter_condition,
        group_by_columns,
        aggregates,
        join,
        order_by_columns,
        output_path: None,
        limit,
    })
}

fn extract_group_by_and_aggregates(
    select: &Select,
    select_columns: &[SelectColumn],
) -> Result<(Vec<String>, Vec<(AggregateFunction, String)>), YatSqlError> {
    let group_by_columns: Vec<String> = match &select.group_by {
        sqlparser::ast::GroupByExpr::Expressions(exprs, _) => exprs
            .iter()
            .map(|e| extract_identifier(e))
            .collect::<Result<Vec<_>, _>>()?,
        _ => Vec::new(),
    };

    let mut aggregates = Vec::new();
    for item in &select.projection {
        if let SelectItem::UnnamedExpr(expr) = item {
            if let Some((func, col)) = extract_aggregate(expr) {
                aggregates.push((func, col));
            }
        }
    }

    Ok((group_by_columns, aggregates))
}

fn extract_aggregate(expr: &Expr) -> Option<(AggregateFunction, String)> {
    match expr {
        Expr::Function(func) => {
            let name = func.name.to_string().to_uppercase();
            let agg_fn = match name.as_str() {
                "COUNT" => AggregateFunction::Count,
                "SUM" => AggregateFunction::Sum,
                "AVG" => AggregateFunction::Avg,
                "MIN" => AggregateFunction::Min,
                "MAX" => AggregateFunction::Max,
                _ => return None,
            };
            let col_name = match &func.args {
                sqlparser::ast::FunctionArguments::List(list) => {
                    list.args.first().and_then(|arg| {
                        match arg {
                            sqlparser::ast::FunctionArg::Unnamed(
                                sqlparser::ast::FunctionArgExpr::Expr(expr),
                            ) => extract_identifier(expr).ok(),
                            _ => None,
                        }
                    })
                }
                _ => None,
            }?;
            Some((agg_fn, col_name))
        }
        _ => None,
    }
}

fn extract_join(select: &Select, _left_alias: &str) -> Result<Option<JoinPlan>, YatSqlError> {
    if select.from.is_empty() || select.from[0].joins.is_empty() {
        return Ok(None);
    }

    let first_join = &select.from[0].joins[0];
    let right_path = match &first_join.relation {
        TableFactor::Table { name, .. } => {
            name.0.iter().filter_map(|part| match part {
                ObjectNamePart::Identifier(ident) => Some(ident.value.clone()),
                _ => None,
            }).collect::<Vec<_>>().join(".")
        }
        _ => return Ok(None),
    };

    let (left_key, right_key) = {
        let constraint = match &first_join.join_operator {
            sqlparser::ast::JoinOperator::Inner(c)
            | sqlparser::ast::JoinOperator::Left(c)
            | sqlparser::ast::JoinOperator::Join(c) => c,
            _ => return Ok(None),
        };
        match constraint {
            sqlparser::ast::JoinConstraint::On(expr) => {
                match expr {
                    Expr::BinaryOp { left, op: _, right } => {
                        (extract_identifier(left).unwrap_or_default(),
                         extract_identifier(right).unwrap_or_default())
                    }
                    _ => return Ok(None),
                }
            }
            _ => return Ok(None),
        }
    };

    Ok(Some(JoinPlan {
        right_table_path: right_path.clone(),
        right_file_format: FileFormat::from_path(&right_path),
        left_key,
        right_key,
    }))
}

fn extract_order_by(query: &sqlparser::ast::Query) -> Result<Vec<OrderByColumn>, YatSqlError> {
    let mut columns = Vec::new();
    if let Some(ref order_by) = query.order_by {
        if let sqlparser::ast::OrderByKind::Expressions(ref exprs) = order_by.kind {
            for expr in exprs {
                let column_name = extract_identifier(&expr.expr)?;
                let direction = match expr.options.asc {
                    Some(false) => SortDirection::Descending,
                    _ => SortDirection::Ascending,
                };
                columns.push(OrderByColumn {
                    column_name,
                    column_index: 0,
                    direction,
                });
            }
        }
    }
    Ok(columns)
}

fn extract_from_clause(select: &Select) -> Result<(String, String), YatSqlError> {
    if select.from.is_empty() {
        return Err(YatSqlError::ParseError(
            "No table found in FROM clause".to_string(),
        ));
    }

    let table_with_joins = &select.from[0];

    let (name_parts, alias) = match &table_with_joins.relation {
        TableFactor::Table { name, alias, .. } => {
            let parts: Vec<String> = name
                .0
                .iter()
                .filter_map(|part| match part {
                    ObjectNamePart::Identifier(ident) => Some(ident.value.clone()),
                    _ => None,
                })
                .collect();

            if parts.is_empty() {
                return Err(YatSqlError::ParseError("Invalid table name".to_string()));
            }

            let alias = alias.as_ref().map(|a| a.name.value.clone());
            (parts, alias)
        }
        _ => {
            return Err(YatSqlError::ParseError(
                "Unsupported FROM clause".to_string(),
            ))
        }
    };

    let table_path = name_parts.join(".");
    let table_alias = alias.unwrap_or_else(|| {
        // Auto-alias: file name without path, dots replaced with underscores
        std::path::Path::new(&table_path)
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or(&table_path)
            .replace('.', "_")
    });

    Ok((table_path, table_alias))
}

fn extract_select_columns(
    select: &Select,
    table_alias: &str,
) -> Result<Vec<SelectColumn>, YatSqlError> {
    let mut columns = Vec::new();

    for item in &select.projection {
        match item {
            SelectItem::Wildcard(_) => {
                columns.push(SelectColumn::All);
            }
            SelectItem::UnnamedExpr(expr) => {
                let col = extract_column_from_expr(expr, table_alias)?;
                columns.push(col);
            }
            SelectItem::ExprWithAlias { expr, alias, .. } => {
                let mut col = extract_column_from_expr(expr, table_alias)?;
                if let SelectColumn::Named { ref mut name, .. } = col {
                    *name = alias.value.clone();
                }
                columns.push(col);
            }
            SelectItem::QualifiedWildcard(_, _) => {
                columns.push(SelectColumn::All);
            }
        }
    }

    if columns.is_empty() {
        return Err(YatSqlError::ParseError(
            "No columns in SELECT clause".to_string(),
        ));
    }

    Ok(columns)
}

fn extract_column_from_expr(
    expr: &Expr,
    _default_alias: &str,
) -> Result<SelectColumn, YatSqlError> {
    match expr {
        Expr::Identifier(ident) => {
            // Due to our custom dialect, "t.id" may be parsed as a single identifier.
            // Split on '.' to extract table alias and column name.
            if let Some(dot_pos) = ident.value.find('.') {
                let (alias, name) = ident.value.split_at(dot_pos);
                Ok(SelectColumn::Named {
                    name: name[1..].to_string(), // skip the dot
                    table_alias: Some(alias.to_string()),
                })
            } else {
                Ok(SelectColumn::Named {
                    name: ident.value.clone(),
                    table_alias: None,
                })
            }
        }
        Expr::CompoundIdentifier(idents) => {
            if idents.len() == 2 {
                Ok(SelectColumn::Named {
                    name: idents[1].value.clone(),
                    table_alias: Some(idents[0].value.clone()),
                })
            } else {
                Err(YatSqlError::ParseError(format!(
                    "Unsupported column reference: {:?}",
                    idents
                )))
            }
        }
        Expr::Wildcard(_) => Ok(SelectColumn::All),
        Expr::Function(_) => Ok(SelectColumn::Function),
        _ => Err(YatSqlError::ParseError(format!(
            "Unsupported SELECT expression: {:?}",
            expr
        ))),
    }
}

/// Extract INTO path from raw SQL string. Returns (sql_without_into, into_path).
fn extract_into_from_sql(sql: &str) -> (String, Option<String>) {
    let upper = sql.to_uppercase();
    if let Some(into_pos) = upper.find(" INTO ") {
        let before_into = &sql[..into_pos];
        let after_into = &sql[into_pos + 6..].trim_start();
        let path: String = after_into
            .chars()
            .take_while(|c| !c.is_whitespace() && *c != ';')
            .collect();
        if !path.is_empty() {
            return (before_into.trim().to_string(), Some(path));
        }
    }
    (sql.to_string(), None)
}

fn parse_where_clause(expr: &Expr) -> Result<FilterCondition, YatSqlError> {
    match expr {
        Expr::BinaryOp { left, op, right } => match op {
            BinaryOperator::And | BinaryOperator::Or => {
                let left_condition = parse_where_clause(left)?;
                let right_condition = parse_where_clause(right)?;
                match op {
                    BinaryOperator::And => Ok(FilterCondition::And(
                        Box::new(left_condition),
                        Box::new(right_condition),
                    )),
                    BinaryOperator::Or => Ok(FilterCondition::Or(
                        Box::new(left_condition),
                        Box::new(right_condition),
                    )),
                    _ => unreachable!(),
                }
            }
            BinaryOperator::Gt
            | BinaryOperator::Lt
            | BinaryOperator::GtEq
            | BinaryOperator::LtEq
            | BinaryOperator::Eq
            | BinaryOperator::NotEq => {
                let column_name = extract_identifier(left)?;
                let value = extract_value(right)?;
                let operator = match op {
                    BinaryOperator::Gt => ComparisonOperator::Gt,
                    BinaryOperator::Lt => ComparisonOperator::Lt,
                    BinaryOperator::GtEq => ComparisonOperator::GtEq,
                    BinaryOperator::LtEq => ComparisonOperator::LtEq,
                    BinaryOperator::Eq => ComparisonOperator::Eq,
                    BinaryOperator::NotEq => ComparisonOperator::NotEq,
                    _ => unreachable!(),
                };
                Ok(FilterCondition::Compare {
                    column_name: column_name.into_bytes(),
                    column_index: 0, // resolved later against header
                    operator,
                    value: value.into_bytes(),
                })
            }
            _ => Err(YatSqlError::ParseError(format!(
                "Unsupported operator in WHERE: {:?}",
                op
            ))),
        },
        _ => Err(YatSqlError::ParseError(format!(
            "Unsupported WHERE expression: {:?}",
            expr
        ))),
    }
}

fn extract_identifier(expr: &Expr) -> Result<String, YatSqlError> {
    match expr {
        Expr::Identifier(ident) => {
            // Handle "t.column" parsed as single identifier due to custom dialect
            if let Some(dot_pos) = ident.value.find('.') {
                Ok(ident.value[dot_pos + 1..].to_string())
            } else {
                Ok(ident.value.clone())
            }
        }
        Expr::CompoundIdentifier(idents) => {
            if idents.len() == 2 {
                Ok(idents[1].value.clone())
            } else {
                Err(YatSqlError::ParseError(format!(
                    "Unsupported identifier: {:?}",
                    idents
                )))
            }
        }
        _ => Err(YatSqlError::ParseError(format!(
            "Expected identifier, got: {:?}",
            expr
        ))),
    }
}

fn extract_value(expr: &Expr) -> Result<String, YatSqlError> {
    match expr {
        Expr::Value(value_with_span) => match &value_with_span.value {
            Value::Number(number, _) => Ok(number.clone()),
            Value::SingleQuotedString(string) | Value::DoubleQuotedString(string) => {
                Ok(string.clone())
            }
            Value::Boolean(boolean) => Ok(boolean.to_string()),
            _ => Err(YatSqlError::ParseError(format!(
                "Unsupported value type: {:?}",
                value_with_span
            ))),
        },
        // MySQL-style: "value" is parsed as a quoted identifier, treat it as a string.
        Expr::Identifier(ident) if ident.quote_style.is_some() => {
            Ok(ident.value.clone())
        }
        _ => Err(YatSqlError::ParseError(format!(
            "Expected a literal value, got: {:?}",
            expr
        ))),
    }
}

fn extract_limit_value(expr: &Expr) -> Option<u64> {
    match expr {
        Expr::Value(value_with_span) => match &value_with_span.value {
            Value::Number(number, _) => number.parse::<u64>().ok(),
            _ => None,
        },
        _ => None,
    }
}

/// Resolve FilterCondition column names against actual header indices.
pub fn resolve_filter_columns(
    condition: &mut FilterCondition,
    column_index_fn: &dyn Fn(&[u8]) -> Option<usize>,
) -> Result<(), YatSqlError> {
    match condition {
        FilterCondition::Compare {
            column_name,
            column_index,
            ..
        } => {
            *column_index = column_index_fn(column_name).ok_or_else(|| {
                let name = String::from_utf8_lossy(column_name).to_string();
                YatSqlError::ColumnNotFound(name)
            })?;
            Ok(())
        }
        FilterCondition::And(left, right) | FilterCondition::Or(left, right) => {
            resolve_filter_columns(left, column_index_fn)?;
            resolve_filter_columns(right, column_index_fn)
        }
    }
}

/// Resolve SelectColumn items to actual column indices.
pub fn resolve_select_columns(
    columns: &[SelectColumn],
    column_index_fn: &dyn Fn(&[u8]) -> Option<usize>,
    total_columns: usize,
) -> Result<Vec<usize>, YatSqlError> {
    let mut indices = Vec::new();

    for column in columns {
        match column {
            SelectColumn::All => {
                for i in 0..total_columns {
                    indices.push(i);
                }
            }
            SelectColumn::Named { name, .. } => {
                let index = column_index_fn(name.as_bytes()).ok_or_else(|| {
                    YatSqlError::ColumnNotFound(name.clone())
                })?;
                indices.push(index);
            }
            SelectColumn::Function => {} // handled by GROUP BY engine
        }
    }

    Ok(indices)
}

/// Build the query pipeline from a QueryPlan.
/// Returns a type-erased Box<dyn QueryEngine>.
pub fn build_query_pipeline(plan: QueryPlan) -> Result<Box<dyn QueryEngine>, YatSqlError> {
    let parser = DelimitedFileParser::open(&plan.table_path, plan.file_format, plan.has_headers)?;

    let mut engine: Box<dyn QueryEngine> = Box::new(ScanEngine::new(parser)?);

    let total_columns = engine.header().len();

    let column_indices =
        resolve_select_columns(&plan.select_columns, &|name| {
            engine.header().iter().position(|h| h.as_slice() == name)
        }, total_columns)?;

    let header_columns: Vec<Vec<u8>> = column_indices
        .iter()
        .map(|&i| engine.header()[i].clone())
        .collect();

    if let Some(mut condition) = plan.filter_condition {
        let header = engine.header();
        resolve_filter_columns(&mut condition, &|name| {
            header.iter().position(|h| h.as_slice() == name)
        })?;
        engine = Box::new(FilterEngine::new(engine, condition));
    }

    // JOIN
    let has_join = plan.join.is_some();
    if let Some(join_plan) = plan.join {
        let right_parser = DelimitedFileParser::open(&join_plan.right_table_path, join_plan.right_file_format, true)?;
        let right_scan = ScanEngine::new(right_parser)?;
        let left_key_index = engine.header().iter()
            .position(|h| std::str::from_utf8(h).unwrap_or("") == join_plan.left_key.as_str())
            .ok_or_else(|| YatSqlError::ColumnNotFound(join_plan.left_key.clone()))?;
        let right_key_index = right_scan.header().iter()
            .position(|h| std::str::from_utf8(h).unwrap_or("") == join_plan.right_key.as_str())
            .ok_or_else(|| YatSqlError::ColumnNotFound(join_plan.right_key.clone()))?;
        engine = Box::new(JoinEngine::new(engine, Box::new(right_scan), left_key_index, right_key_index)?);
    }

    // GROUP BY
    if !plan.group_by_columns.is_empty() || !plan.aggregates.is_empty() {
        let header = engine.header();
        let group_indices: Vec<usize> = plan.group_by_columns.iter().map(|col| {
            header.iter().position(|h| {
                std::str::from_utf8(h).unwrap_or("") == col.as_str()
            }).ok_or_else(|| YatSqlError::ColumnNotFound(col.clone()))
        }).collect::<Result<Vec<_>, _>>()?;

        let agg_indices: Vec<(AggregateFunction, usize)> = plan.aggregates.iter().map(|(func, col)| {
            let idx = header.iter().position(|h| {
                std::str::from_utf8(h).unwrap_or("") == col.as_str()
            }).ok_or_else(|| YatSqlError::ColumnNotFound(col.clone()))?;
            Ok((func.clone(), idx))
        }).collect::<Result<Vec<_>, YatSqlError>>()?;

        engine = Box::new(GroupByEngine::new(engine, group_indices, agg_indices)?);
    }

    if !plan.order_by_columns.is_empty() {
        let header = engine.header();
        let mut order_by_columns = plan.order_by_columns;
        for col in &mut order_by_columns {
            col.column_index = header
                .iter()
                .position(|h| h.as_slice() == col.column_name.as_bytes())
                .ok_or_else(|| YatSqlError::ColumnNotFound(col.column_name.clone()))?;
        }
        let order_col = &order_by_columns[0];
        engine = Box::new(OrderByEngine::new(engine, order_col.column_index, order_col.direction)?);
    }

    let has_group_by_or_join = !plan.group_by_columns.is_empty() || has_join;
    if !has_group_by_or_join {
        engine = Box::new(ProjectionEngine::new(engine, column_indices));
    }

    if let Some(limit) = plan.limit {
        engine = Box::new(LimitEngine::new(engine, limit));
    }

    if let Some(output_path) = plan.output_path {
        let delimiter = plan.file_format.delimiter();
        engine = Box::new(OutputWriter::new(engine, &output_path, delimiter, header_columns)?);
    }

    Ok(engine)
}
