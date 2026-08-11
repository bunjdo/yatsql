# yatsql
yet another tabular SQL

usage: yatsql [OPTIONS] <SQL_QUERY>

```bash
cargo build

./target/debug/yatsql 'SELECT * FROM testdata/test_table.csv AS test_table WHERE b > 20 OR a = "a1" INTO ./output.tsv'
```
