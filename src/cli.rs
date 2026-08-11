use clap::Parser;

#[derive(Parser, Debug)]
#[command(name = "yatsql", version = "0.1.0", about = "Query files using SQL syntax")]
pub struct Cli {
    /// SQL query string. Example: 'SELECT * FROM data.csv WHERE col = "value" INTO output.csv'
    #[arg()]
    pub query: String,

    /// Memory limit in megabytes for query execution (default: 512)
    #[arg(long = "memory-limit", default_value = "512")]
    pub memory_limit: u64,
}
