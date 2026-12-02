# csv

RFC 4180 CSV: parse text to records or to a header-keyed table, and write records back.

**Authority: none.** No function takes a capability ([authority.txt](authority.txt)); the caller reads and writes the files.

## API

| Item | Meaning |
|---|---|
| `parse(text: Str) -> Result<List<List<Str>>, CsvErr>` | every record's fields; records may differ in length |
| `records(text: Str) -> Result<List<Record>, CsvErr>` | the same, each with the line it starts on |
| `parse_table(text: Str) -> Result<Table, CsvErr>` | the first record is the header; every other record must have as many fields; a repeated column name is an error |
| `parse_rows(text: Str) -> Result<Rows, CsvErr>` | as `parse_table`, but a record of another length is its own row's `Err`, so one ragged record rejects that row, not the file; each row keeps the line its record starts on |
| `table(header: List<Str>, rows: List<List<Str>>) -> Result<Table, CsvErr>` | the same checks on lists; an error's line is the record (1 the header) and its column the field |
| `field(s: Str) -> Str` | one field as written: quoted when it holds `,` `"` CR or LF, `"` doubled |
| `record(fields: List<Str>) -> Str` | one record without its line end |
| `write_row(fields: List<Str>) -> Str` | one record and its CRLF |
| `write(rows: List<List<Str>>) -> Str` | records, each ending in CRLF |
| `write_lf(rows: List<List<Str>>) -> Str` | records, each ending in LF (a line end inside a field stays, quoted) |
| `write_table(t: Table) -> Str` | the header, then each row in the header's order |
| `err_to_str(e: CsvErr) -> Str` | `LINE:COL: message` |
| `struct CsvErr { line: Int, col: Int, msg: Str }` | 1-based line and column (in characters) of the offending text |
| `struct Record { line: Int, fields: List<Str> }` | |
| `struct Row { line: Int, fields: Map<Str, Str> }` | a row of `parse_rows`: its record's first line, its fields by column |
| `struct Rows { header: List<Str>, rows: List<Result<Row, CsvErr>> }` | |
| `struct Table { priv header: List<Str>, priv rows: List<Map<Str, Str>> }` | read anywhere, built only by `parse_table` and `table` (`priv`, L38): no column named twice, every row has every column |

## Rules

- CRLF, LF and a lone CR each end a record; the last record's line end is optional. Fields keep their spaces.
- A quoted field may hold `,`, `""` (one `"`), CR and LF. After its closing quote comes `,`, a line end or the end of the text.
- A blank line is no record, so `write` writes a record of one empty field as `""`, and a record with no fields as `""` too: `parse(write(rows)) == rows` for every `rows` whose records each have a field.
- Errors: a quoted field never closed (at its opening quote), text after a closing quote, `"` in an unquoted field; for a table: no header, a column named twice, a record with another number of fields (at its first extra field, or its start). `parse_rows` gives the last as that row's `Err`, the same text and position; the others still refuse the whole text (a quote never closed runs to its end).

```
$ cat examples/data/orders.csv
customer,item,cents
"Smith, Jane",apple,120
...
$ cd examples && kio run totals.kio --dir input=data:ro --dir out=/tmp/totals
main : input read, out write
Ok("2 customers from 4 orders")
```

## Cost

About 370 fuel per input byte through `parse_table` and a `Map` per row (a 620 KB file: 228M fuel, 26 ms); about 160 through `parse`. `field` scans a value of up to 24 bytes once and a longer one with four `contains` (about 200 fuel each): an 8-field export record writes in about 8,000 fuel, 9,400 before LIB34. Under `--listen`'s 10M fuel per request, that is a body of about 27 KB through `parse_table` ([FRICTION.md](../FRICTION.md)).
