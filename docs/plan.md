Yatsql - cli tool for querying files using SQL syntax.

currently supported file types: CSV, TSV, JSONL (json lines)
should be easily extendable for more file formats (including binary ones) in future

Architecture:

- file parsers:
    - module with parsers for each file type.
    - ideally each parser should be a class-like structure with common interface for reading and writing data
- query engines:
    - module for executing SQL queries on the data read by the parsers
    - should support basic SQL operations like SELECT, WHERE, JOIN, GROUP BY, etc.
    - should be able to handle large datasets efficiently, possibly using streaming or chunking
- query builder:
    - module for constructing a chain of commands using query engines based on input SQL query

Implementation requirements:

- use Rust
- use sqlparser crate for parsing SQL queries
- avoid using external database engines, implement query execution in Rust
- avoid memory allocation during query execution, use pre-allocated buffers and streaming where possible
- ideally buffers should be allocated inside the data owners, i.e. the file parsers, and passed to the query engines for
  processing
- query engines may use their own buffers for intermediate results, but should avoid allocating new memory during query
  execution
- buffers specification:
    - ideally, each buffer should be a ring buffer with a fixed size (size to be determined based on expected data sizes
      and memory constraints)
    - parsers and query engines should be able to read from and write to these buffers concurrently as fast as they can
      until the buffer is full, at which point they should block until space is available
    - consumers of the parsers and query engines should be able to read from the buffers concurrently as fast as they
      can until the buffer is empty, at which point they should block until data is available
    - buffers should be able to handle backpressure, i.e. if the consumer is slower than the producer, the producer
      should block until the consumer catches up
- must be able to perform complex operations such as JOINS and ORDER BY for multi-gigabyte or even multi-terrabyte files
  without using a lot of RAM
    - should have configurable memory limit for query execution with default value of 512 mb
- SQL dialect:
    - MYSQL-like syntaxis
    - table names are posix or Windows file paths
        - relative (from cli pwd location) and absolute paths should be supported
        - `AS` syntaxis for renaming long file paths should be supported
        - if alias is not provided, file name with extension should be used as table name (without path, all dots in
          the file name should be replaced with underscores)
        - the behavior in case of multiple files with the same name but different paths is undefined, but should be
          avoided
        - unqualified column reference allowed when there's only one table
- JSONL handling:
    - JSONL is a file type that consists of zero or more lines, each line is a valid JSON object
    - dot notation should be supported for accessing nested fields in JSON objects
    - for accessing nested arrays, the `[]` notation should be supported, e.g. `myfile.column1[0].column2` should return
      a value of `column2` from first objects in the array `column1`
- NULL handling:
    - Empty fields should be treated as empty strings, not NULLs
    - Missing values (should only be possible in JSONL) should be treated as NULLs
    - in arithmetics operations, empty strings should be treated as NULLs
- Error handling:
    - if a file is not found, the program should return an error and exit
    - if a file is not readable, the program should return an error and exit
    - if a file is not in the expected format, the program should return an error and exit
    - if a SQL query is invalid, the program should return an error and exit
    - if a SQL query references a non-existent column, the program should return an error and exit in cases where
      existence of the column can be determined by only looking at the file headers (CSV, TSV)
    - otherwise the program should try to execute the query without prematurely exiting (with fallbacks to NULLs for
      values that cannot be computed)
- Concurrency:
    - the program should be able to utilize multiple CPU cores for parsing and query execution
    - the program should be able to handle multiple files concurrently, each file should be parsed in its own thread
    - it is expected that execution will be I/O bound, so I/O operations should have the highest priority, and CPU-bound
      operations should be executed in parallel as much as possible
- Data types:
    - data types are heavily dependent on the file format and the way data is represented in the file
    - for CSV and TSV, all data is represented as strings, so the program should treat all data as strings
        - but, if a column is used in an arithmetic operation, the program should try to parse the values in that column
          as numbers (integers or floats) and treat them as such
    - JSONL files can have more complex data types, so the program should be able to handle nested objects and arrays,
      as well as different data types (strings, numbers, booleans, nulls)
    - whenever different data types are encountered in a column, the program should try to coerce them into a common
      type
    - manual CAST operations should be supported to help resolving ambiguities
- operations that exceed available RAM:
    - use intermediate data that is written to temporary files on disk and cleaned up on query completion
    - Use per-query external algorithms:
        - WHERE: Streaming scan + filter (no intermediate data writes necessary)
        - ORDER BY: External merge sort (per-query temp files)
        - GROUP BY (small groups): In-memory hash map
        - GROUP BY (large groups, as a fallback when small groups approach exceed predefined threshold): External hash
          aggregation (grace-style partitioning)
            - predefined threshold is some chunk of available RAM that is reserved for that particular GROUP BY query
              engine
            - the amount of RAM reserved for GROUP BY (and any other query engine that needs to use internal cache) can
              be roughly estimated based on the total available RAM and the number of query engines that are expected to
              be used
        - JOIN: Grace hash join with recursive partitioning
- TSV/CSV files without headers:
    - by default, the program should assume that the first line of the file is a header line and use it to determine
      column names
    - this behavior can be overridden by ` WITH (has_headers = false)` SQL clause.
    - if the file does not have headers, default column names like `column1`, `column2` should be available.

Use-cases (examples):

- finding rows with column a="value" in 1 terrabyte tsv file.
- joining two 10-gb files by columns a and b using no more than 512 mb of RAM

CLI usage example:

```bash
yatsql 'SELECT * FROM path/to/myfile.csv AS myfile WHERE myfile.column1 = "value" INTO ./output.tsv'
```

```bash
yatsql 'SELECT * FROM path/to/myfile.csv WHERE myfile_csv.column1 = "value" INTO ./output.tsv'
```

```bash
# 1024 - 1 GB of RAM limit (for full RAM usage)
yatsql 'SELECT * FROM path/to/myfile.csv WHERE column1 = "value" INTO ./output.tsv' --memory-limit 1024
```

Code style preferences:

- do not write code comments unless absolutely necessary. Example of good comments - explanation of where magic constant
  value is coming from.
- use full descriptive struct and variable names. Avoid extensive abbreviation (it is OK if it is widely used) and
  single-letter variable names.
- write tests as you go, but only for functions/methods that are actually calculating something and for public
  interface.
    - keep unit tests small and fast, integration tests will be created separately.
