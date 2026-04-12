use sqlparser::ast::{BinaryOperator, Expr, ObjectNamePart, Select, SelectItem, SetExpr, Statement, TableFactor, Value};
use crate::io::file_reader::FileReader;
use crate::io::file_writer::FileWriter;
use crate::io::selector::Selector;
use crate::io::filter::{Filter, Condition, ComparisonOp};
use crate::io::traits::LineReader;
use crate::utils::derive_delimiter;

pub trait Builder {
    type Output;
    fn build(self) -> anyhow::Result<Self::Output>;
}

impl Builder for Statement {
    type Output = Box<dyn LineReader>;
    fn build(self) -> anyhow::Result<Self::Output> {
        match self {
            Statement::Query(query) => {
                log::debug!("query: {:#?}", query);
                match *query.body {
                    SetExpr::Select(select) => {
                        log::debug!("Select statement: {:#?}", select);
                        select.build()
                    },
                    _ => Err(anyhow::anyhow!("Only SELECT statements are supported.")),
                }
            },
            _ => Err(anyhow::anyhow!("Only SELECT statements are supported.")),
        }
    }
}

impl Builder for Select {
    type Output = Box<dyn LineReader>;
    fn build(self) -> anyhow::Result<Self::Output> {
        log::debug!("SELECT: {:#?}", self);
        let mut selected_columns: Vec<&[u8]> = Vec::new();
        self.projection.iter().for_each(|item| {
            log::debug!("Projection item: {:#?}", item);
            match item {
                SelectItem::UnnamedExpr(expression) => {
                    match expression {
                        Expr::Identifier(identifier) => {
                            selected_columns.push(identifier.value.as_bytes())
                        }
                        Expr::CompoundIdentifier(_) => {}
                        Expr::CompoundFieldAccess { .. } => {}
                        Expr::JsonAccess { .. } => {}
                        Expr::IsFalse(_) => {}
                        Expr::IsNotFalse(_) => {}
                        Expr::IsTrue(_) => {}
                        Expr::IsNotTrue(_) => {}
                        Expr::IsNull(_) => {}
                        Expr::IsNotNull(_) => {}
                        Expr::IsUnknown(_) => {}
                        Expr::IsNotUnknown(_) => {}
                        Expr::IsDistinctFrom(_, _) => {}
                        Expr::IsNotDistinctFrom(_, _) => {}
                        Expr::IsNormalized { .. } => {}
                        Expr::InList { .. } => {}
                        Expr::InSubquery { .. } => {}
                        Expr::InUnnest { .. } => {}
                        Expr::Between { .. } => {}
                        Expr::BinaryOp { .. } => {}
                        Expr::Like { .. } => {}
                        Expr::ILike { .. } => {}
                        Expr::SimilarTo { .. } => {}
                        Expr::RLike { .. } => {}
                        Expr::AnyOp { .. } => {}
                        Expr::AllOp { .. } => {}
                        Expr::UnaryOp { .. } => {}
                        Expr::Convert { .. } => {}
                        Expr::Cast { .. } => {}
                        Expr::AtTimeZone { .. } => {}
                        Expr::Extract { .. } => {}
                        Expr::Ceil { .. } => {}
                        Expr::Floor { .. } => {}
                        Expr::Position { .. } => {}
                        Expr::Substring { .. } => {}
                        Expr::Trim { .. } => {}
                        Expr::Overlay { .. } => {}
                        Expr::Collate { .. } => {}
                        Expr::Nested(_) => {}
                        Expr::Value(_) => {}
                        Expr::Prefixed { .. } => {}
                        Expr::TypedString(_) => {}
                        Expr::Function(_) => {}
                        Expr::Case { .. } => {}
                        Expr::Exists { .. } => {}
                        Expr::Subquery(_) => {}
                        Expr::GroupingSets(_) => {}
                        Expr::Cube(_) => {}
                        Expr::Rollup(_) => {}
                        Expr::Tuple(_) => {}
                        Expr::Struct { .. } => {}
                        Expr::Named { .. } => {}
                        Expr::Dictionary(_) => {}
                        Expr::Map(_) => {}
                        Expr::Array(_) => {}
                        Expr::Interval(_) => {}
                        Expr::MatchAgainst { .. } => {}
                        Expr::Wildcard(_) => {}
                        Expr::QualifiedWildcard(_, _) => {}
                        Expr::OuterJoin(_) => {}
                        Expr::Prior(_) => {}
                        Expr::Lambda(_) => {}
                        Expr::MemberOf(_) => {}
                    }
                }
                SelectItem::ExprWithAlias { .. } => {}
                SelectItem::QualifiedWildcard(_, _) => {}
                SelectItem::Wildcard(_) => {}
            }
        });
        log::debug!("Selected columns: {:#?}", selected_columns);
        let mut table_name: Option<String> = None;
        for select_from in self.from {
            match &select_from.relation {
                TableFactor::Table { name, .. } => {
                    // for part in &name.0 {
                    //     log::debug!("Table name part: {:#?}", part);
                    //
                    // }
                    let name = &name.0[0];
                    match name {
                        ObjectNamePart::Identifier(name) => {
                            table_name = Option::from(name.value.to_string());
                            log::debug!("Table in FROM clause: {:#?}", table_name);
                        }
                        ObjectNamePart::Function(_) => {}
                    }
                }
                TableFactor::Derived { .. } => {}
                TableFactor::TableFunction { .. } => {}
                TableFactor::Function { .. } => {}
                TableFactor::UNNEST { .. } => {}
                TableFactor::JsonTable { .. } => {}
                TableFactor::OpenJsonTable { .. } => {}
                TableFactor::NestedJoin { .. } => {}
                TableFactor::Pivot { .. } => {}
                TableFactor::Unpivot { .. } => {}
                TableFactor::MatchRecognize { .. } => {}
                TableFactor::XmlTable { .. } => {}
                TableFactor::SemanticView { .. } => {}
            }
        }
        let mut into_tablenames: Vec<String> = Vec::new();
        if let Some(select_into) = self.into {
            for part in select_into.name.0 {
                log::debug!("INTO clause table name part: {:#?}", part);
                match part {
                    ObjectNamePart::Identifier(name) => {
                        into_tablenames.push(name.value);
                    }
                    ObjectNamePart::Function(_) => {}
                }
            }
        }

        if table_name.is_none() {
            return Err(anyhow::anyhow!("No table found in FROM clause."));
        }
        let table_name = table_name.unwrap();
        log::debug!("Table to query: {}", table_name);

        let reader = FileReader::open(&table_name)?;
        let delimiter = derive_delimiter(&table_name);

        // Apply WHERE clause filter if present
        let mut result: Box<dyn LineReader> = if let Some(selection) = self.selection {
            log::debug!("WHERE clause found: {:#?}", selection);
            let mut filter = Filter::new(Box::new(reader), delimiter)?;
            filter.read_header()?;

            if let Some(condition) = parse_where_condition(&selection)? {
                filter.set_condition(condition);
            }

            Box::new(filter)
        } else {
            Box::new(reader)
        };

        let mut selector = Selector::new(result, delimiter)?;
        selector.read_header()?;
        selector.set_rules(&selected_columns)?;

        result = Box::new(selector);

        for into_tablename in into_tablenames {
            result = Box::new(
                FileWriter::new(
                    result,
                    &into_tablename
                )?
            );
        }

        Ok(result)
    }
}

/// Parse WHERE clause expression into a Condition
fn parse_where_condition(expr: &Expr) -> anyhow::Result<Option<Condition>> {
    match expr {
        Expr::BinaryOp { left, op, right } => {
            match op {
                BinaryOperator::And => {
                    let left_cond = parse_where_condition(left)?;
                    let right_cond = parse_where_condition(right)?;
                    if let (Some(l), Some(r)) = (left_cond, right_cond) {
                        Ok(Some(Condition::And(Box::new(l), Box::new(r))))
                    } else {
                        Ok(None)
                    }
                }
                BinaryOperator::Or => {
                    let left_cond = parse_where_condition(left)?;
                    let right_cond = parse_where_condition(right)?;
                    if let (Some(l), Some(r)) = (left_cond, right_cond) {
                        Ok(Some(Condition::Or(Box::new(l), Box::new(r))))
                    } else {
                        Ok(None)
                    }
                }
                BinaryOperator::Gt | BinaryOperator::Lt | BinaryOperator::GtEq |
                BinaryOperator::LtEq | BinaryOperator::Eq | BinaryOperator::NotEq => {
                    let column = extract_identifier(left)?;
                    let value = extract_value(right)?;
                    let comparison_op = match op {
                        BinaryOperator::Gt => ComparisonOp::Gt,
                        BinaryOperator::Lt => ComparisonOp::Lt,
                        BinaryOperator::GtEq => ComparisonOp::Ge,
                        BinaryOperator::LtEq => ComparisonOp::Le,
                        BinaryOperator::Eq => ComparisonOp::Eq,
                        BinaryOperator::NotEq => ComparisonOp::Ne,
                        _ => return Err(anyhow::anyhow!("Unsupported operator")),
                    };
                    Ok(Some(Condition::Compare {
                        column: column.as_bytes().to_vec(),
                        op: comparison_op,
                        value: value.as_bytes().to_vec(),
                    }))
                }
                _ => Err(anyhow::anyhow!("Unsupported WHERE operator: {:?}", op)),
            }
        }
        _ => Err(anyhow::anyhow!("Unsupported WHERE expression type")),
    }
}

/// Extract identifier (column name) from expression
fn extract_identifier(expr: &Expr) -> anyhow::Result<String> {
    match expr {
        Expr::Identifier(ident) => Ok(ident.value.clone()),
        Expr::CompoundIdentifier(idents) => {
            Ok(idents.last()
                .ok_or_else(|| anyhow::anyhow!("Empty compound identifier"))?
                .value.clone())
        }
        _ => Err(anyhow::anyhow!("Expected identifier, got: {:?}", expr)),
    }
}

/// Extract value from expression
fn extract_value(expr: &Expr) -> anyhow::Result<String> {
    match expr {
        Expr::Value(value_with_span) => match &value_with_span.value {
            Value::Number(n, _) => Ok(n.clone()),
            Value::SingleQuotedString(s) | Value::DoubleQuotedString(s) => Ok(s.clone()),
            Value::Boolean(b) => Ok(b.to_string()),
            _ => Err(anyhow::anyhow!("Unsupported value type: {:?}", value_with_span)),
        },
        Expr::Identifier(ident) => Ok(ident.value.clone()),
        _ => Err(anyhow::anyhow!("Expected value, got: {:?}", expr)),
    }
}
