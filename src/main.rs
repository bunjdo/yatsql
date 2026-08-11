mod cli;
mod engines;
mod error;
mod parsers;
mod query;
mod types;

use clap::Parser;
use crate::cli::Cli;
use crate::query::{build_query_pipeline, parse_sql_to_plan};

fn main() -> anyhow::Result<()> {
    env_logger::Builder::from_env(
        env_logger::Env::default().default_filter_or("warn"),
    )
    .init();

    let cli = Cli::parse();

    log::info!("Query: {}", cli.query);
    log::info!("Memory limit: {} MB", cli.memory_limit);

    let plan = parse_sql_to_plan(&cli.query)?;
    let mut engine = build_query_pipeline(plan)?;

    let has_into = query_has_into(&cli.query);
    let mut header_printed = false;

    loop {
        let row_ptr: *const types::RowSlice;
        let buffer_len: usize;
        {
            row_ptr = match engine.next_row() {
                Ok(row) => row as *const types::RowSlice,
                Err(crate::error::YatSqlError::EndOfFile) => break,
                Err(error) => {
                    eprintln!("Error: {}", error);
                    std::process::exit(1);
                }
            };
            buffer_len = engine.buffer().len();
        }
        let row = unsafe { &*row_ptr };
        let buffer = unsafe { std::slice::from_raw_parts(engine.buffer().as_ptr(), buffer_len) };
        let row_data: Vec<String> = row
            .iter()
            .map(|range| {
                let end = range.end.min(buffer.len());
                let start = range.start.min(end);
                String::from_utf8_lossy(&buffer[start..end]).to_string()
            })
            .collect();

        if !has_into {
            if !header_printed {
                print_header(engine.header());
                header_printed = true;
            }
            println!("{}", row_data.join("\t"));
        }
    }

    if has_into {
        if let Some(path) = extract_output_path_from_sql(&cli.query) {
            eprintln!("Output written to {}", path);
        }
    }

    Ok(())
}

fn print_header(header: &[Vec<u8>]) {
    let names: Vec<&str> = header
        .iter()
        .map(|col| std::str::from_utf8(col).unwrap_or("<invalid>"))
        .collect();
    println!("{}", names.join("\t"));
}

fn query_has_into(sql: &str) -> bool {
    sql.to_uppercase().contains("INTO ")
}

fn extract_output_path_from_sql(sql: &str) -> Option<String> {
    let upper = sql.to_uppercase();
    let into_pos = upper.find("INTO ")?;
    let after_into = &sql[into_pos + 5..].trim();
    let path: String = after_into
        .chars()
        .take_while(|c| !c.is_whitespace() && *c != ';')
        .collect();
    if path.is_empty() {
        None
    } else {
        Some(path)
    }
}
