# Transfers

A transfer is the server's reading of a spreadsheet and its writing of what the file holds, as items or as the rows of a table. It runs on the server so that every app and agent reaches it the same way. A client that parsed the file itself would give no offline import, so Marfa has none: an import needs the server, and a large import replayed later from a queue would no longer match the preview its owner confirmed. A transfer is a resource of its own, started with `POST /transfers`, read with `GET /transfers/{id}`, confirmed with `POST /transfers/{id}/confirm` and canceled with `POST /transfers/{id}/cancel`.

A transfer is an import, which reads a file and writes records, or an export, which reads records and writes a file. A transfer is in one phase: `queued`, `reading`, `previewed`, `writing`, `completed`, `failed`, `canceled` or `expired`. It carries its target, its progress, its preview once the file is read and its report once it ends. An export has no target or preview, and is never `previewed` or `writing`. A file problem or a stop ends it as `failed` with an `error` holding a `code` and a `message`.

## Starting a transfer

### `transfers/start-previews`

When a caller sends `POST /transfers` with an import that names a readable file and a target and does not set `confirm`, the server MUST answer `202` with the transfer, which ends reading as `previewed` with a preview of the records and saves no item.

**Reason:** an owner sees what an import will do before anything changes.

**Tests:** `compliance/transfers.test.ts › answers 202 with the transfer and previews an import without saving any item`.

### `transfers/inline-content`

When a start names `content` instead of a blob, the server MUST read the text it carries as the file.

**Tests:** `compliance/transfers-edges.test.ts › reads inline content with no file stored and holds none`.

### `transfers/start-confirm-true`

When a start sets `confirm` to true, the server MUST write the records as soon as the file is read, without waiting at `previewed`.

**Tests:** `compliance/transfers.test.ts › writes at once when the import says confirm and never waits at previewed`.

### `transfers/caller-gone`

When a start or a confirm of a transfer is saved and its connection closes before the server answers, the server MUST run the transfer as it would have for an answered request.

**Reason:** a second confirm is refused, so a transfer nothing ran would stand still until the owner canceled it.

**Tests:** `compliance/caller-gone.test.ts › reads an import to its preview`, `› writes a confirmed import`.

### `transfers/start-invalid`

If a start names no file, more than one file, or no target, then the server MUST answer `400` and start no transfer.

**Tests:** `compliance/transfers-edges.test.ts › answers 400 to a start that names no file, two files or no target`.

### `transfers/start-content-encoding`

If a start names both `content` and `encoding`, then the server MUST answer `400 validation_error` naming both fields and start no transfer.

**Reason:** the text of `content` is always UTF-8, so an `encoding` sent with it would be ignored, and an agent that sent one would believe the file was read in it. `encoding` applies to a blob (`transfers/encoding-named`).

**Tests:** `compliance/transfers-edges.test.ts › answers 400 to a start that sends content with an encoding, and starts a transfer when the encoding is left out`.

### `transfers/start-format`

If a start names an import `format` other than `csv`, `tsv`, `json`, `jsonl` or `xlsx`, then the server MUST answer `400 validation_error` and start no transfer.

**Reason:** a format the server does not read would otherwise start a transfer that ends `failed` after the caller has waited for it, as an export's format is refused at the start (`transfers/export-invalid`).

**Tests:** `compliance/transfers-edges.test.ts › answers 400 to an import whose format Marfa does not read, and starts a transfer when it names one`.

### `transfers/start-replay`

When a start repeats an `Idempotency-Key` with the same body, the server MUST answer with the transfer the first start made and start no second.

**Tests:** `compliance/transfers-edges.test.ts › answers a replay of the same key with the same transfer and starts no second`, `compliance/transfers-credential.test.ts › answers the token a refresh issued with the same transfer, which that token reads`.

### `transfers/start-replay-chain`

If an app's access token repeats a start under an `Idempotency-Key` that a token of another refresh chain of the same app first sent, then the server MUST answer `404 transfer_not_found` and start no transfer.

**Reason:** an `Idempotency-Key` belongs to the app and person (`items/idempotency-signed-in`), but a transfer belongs to one refresh chain, and the kept answer names a transfer the other chain may not use.

**Tests:** `compliance/transfers-credential.test.ts › refuses a token of another refresh chain of the same app 404 transfer_not_found and starts no second`.

### `transfers/blob-unreadable`

If a start names a blob that the caller neither uploaded nor may read through an item, then the server MUST answer `404 blob_not_found`.

**Reason:** a file a caller uploaded is the caller's to import without an item to hold it, and any other file is read only with the access that decides a download.

**Tests:** `compliance/transfers-edges.test.ts › starts at once with a file the starting key uploaded and no item holds, and answers 404 blob_not_found to a key that neither uploaded it nor may read it`.

## Reading the file

### `transfers/start-write-refused`

If a credential starts an import of items of a type, of rows into an item's table, or of rows into a new table, and the credential may not write there, then the server MUST answer `403 type_not_permitted` and start no transfer.

**Reason:** a transfer that may write nothing would hold a file and an open transfer until it fails.

**Tests:** `compliance/transfers-limits.test.ts › refuses a start a read-only key may not write, for items, rows and a new table, and starts nothing`.

### `transfers/start-write-replay`

When a start is sent again under the same `Idempotency-Key` after its credential lost write to the import's target, the server MUST answer it as it answers a new start by that credential, and not with the first answer.

**Reason:** the first answer names a transfer the credential may no longer start.

**Tests:** `compliance/transfers-limits.test.ts › answers a start sent again after its key lost write as it answers a new start`.

### `transfers/start-read-refused`

If a credential starts an export whose `type` names a type the credential may not read, neither by its type map nor, for a plugin's connector key, through its mapping (`plugins/reach-list-own`), then the server MUST answer `403 type_not_permitted` and start no transfer.

**Reason:** an export that may read nothing it names would hold an open transfer until it fails.

**Tests:** `compliance/transfers-limits.test.ts › refuses an export of a type or a table the key may not read, and starts nothing`, `compliance/transfers-export-mapped.test.ts › answers its export withheld with no file once the mapping no longer reads the type, and whole again once it does`.

### `transfers/start-rows-unreadable`

If a credential starts an export of the rows of an item's table, and the item does not exist or the credential may not read it, then the server MUST answer `404 item_not_found` and start no transfer.

**Reason:** an item the credential may not read is answered as one that does not exist, so the answer does not tell it the item is there.

**Tests:** `compliance/transfers-limits.test.ts › refuses an export of a type or a table the key may not read, and starts nothing`.

### `transfers/start-view-unreadable`

If a credential starts an export of a saved view, and the ID it names is not a view or is a view the credential may not read, then the server MUST answer `404 item_not_found` and start no transfer.

**Reason:** an export of a view reads the view's items through the view, and a view the credential may not read is answered as one that does not exist, as `transfers/start-rows-unreadable` answers an item.

**Tests:** `compliance/transfers-limits.test.ts › refuses an export of a view the key may not read, or that does not exist, with 404 item_not_found and starts nothing`.

### `transfers/start-read-replay`

When an export's start is sent again under the same `Idempotency-Key` after its credential lost read of the type, the item or the view the export names, the server MUST answer it as it answers a new start by that credential, and not with the first answer.

**Reason:** the first answer names a transfer the credential may no longer start.

**Tests:** `compliance/transfers-limits.test.ts › answers an export's start sent again after its key lost read as it answers a new start`.

### `transfers/encodings`

When a file is Windows-1252 text or UTF-8 text that starts with a byte order mark, the server MUST read its text with every character intact.

**Tests:** `compliance/transfers.test.ts › reads a Windows-1252 file and a UTF-8 file with a byte order mark with their text intact`.

### `transfers/sheet-needed`

If a workbook has several sheets and the start names none, then the server MUST end the transfer as `failed` with the error code `sheet_needed`.

**Tests:** `compliance/transfers-edges.test.ts › fails a workbook of several sheets with sheet_needed when none is named, and reads the sheet that is named`, `cli/transfer-files.test.ts › reads a workbook, asks for its sheet when it has several, and keeps a number and a text as they are`.

### `transfers/sheet-named`

When a start names a sheet of a workbook, the server MUST read that sheet.

**Tests:** `compliance/transfers-edges.test.ts › fails a workbook of several sheets with sheet_needed when none is named, and reads the sheet that is named`.

### `transfers/records-limit`

If a file holds more than 100000 records, then the server MUST end the transfer as `failed` with the error code `too_many_records` and save no item.

**Tests:** `compliance/transfers-edges.test.ts › fails a file of more than 100000 records with too_many_records and saves nothing`, `cli/transfer-files.test.ts › refuses a file of more than 100,000 records before it saves any`.

### `transfers/size-limit`

If a file is larger than 64 MiB, then the server MUST end the transfer as `failed` with the error code `file_too_large` and save no item.

**Tests:** `compliance/transfers-edges.test.ts › fails a file of more than 64 MiB with file_too_large and saves nothing`.

### `transfers/blob-held`

While a transfer is open, the server MUST keep the blob it reads from being purged as an orphan.

**Tests:** `compliance/transfers-lifecycle.test.ts › keeps a blob a transfer reads from being purged while the transfer is open`.

### `transfers/import-formats`

When an import names the format `csv`, `tsv`, `json`, `jsonl` or `xlsx`, the server MUST read the file as CSV, TSV, a JSON list of objects, JSON Lines or an Excel workbook.

**Reason:** a person imports the file the spreadsheet or the other program wrote, without converting it first.

**Tests:** `cli/transfer-files.test.ts › reads TSV, JSON and JSON Lines files by their extension, and a format that is named over a name that says none`, `› reads a workbook, asks for its sheet when it has several, and keeps a number and a text as they are`, `cli/items-transfer.test.ts › writes each format and reads each back as nothing to change`.

### `transfers/encoding-named`

When an import that names a blob also names an `encoding`, the server MUST read the file's text in that encoding.

**Tests:** `cli/transfer-files.test.ts › reads a file in the encoding it is named in, ignores a byte order mark, and refuses a file that is not in the encoding it is read as`.

### `transfers/text-invalid`

If a file's text is not valid in the encoding it is read in, UTF-8 where the import names none, then the server MUST end the transfer as `failed` and save no record.

**Reason:** a guessed encoding would store the wrong characters without saying so.

**Tests:** `cli/transfer-files.test.ts › reads a file in the encoding it is named in, ignores a byte order mark, and refuses a file that is not in the encoding it is read as`.

### `transfers/byte-order-mark`

The server MUST NOT read a UTF-8 byte order mark at the start of a file as part of its first header.

**Tests:** `cli/transfer-files.test.ts › reads a file in the encoding it is named in, ignores a byte order mark, and refuses a file that is not in the encoding it is read as`.

### `transfers/header-refused`

If a file's header row leaves a column unnamed or names two columns alike, then the server MUST end the transfer as `failed` and save no record.

**Tests:** `cli/transfer-files.test.ts › refuses a header row that leaves a column unnamed or names one twice, and saves nothing`.

### `transfers/columns-limit`

If a file has more than 16384 columns, then the server MUST end the transfer as `failed` with the error code `too_many_columns` and save no record.

**Reason:** 16384 is the most columns a spreadsheet holds, and the server reads each header before it reads a record.

**Tests:** `compliance/transfers-limits.test.ts › fails a file of more than 16384 columns with too_many_columns and saves nothing`.

### `transfers/workbook-arrays-limit`

If the array formulas of a sheet cover more than 5000000 cells of the rows it holds, counting a cell once for each formula that covers it, then the server MUST end the transfer as `failed` with the error code `too_many_cells` and save no record.

**Reason:** the work a sheet asks for stays in proportion to what it holds.

**Tests:** `compliance/transfers-edges.test.ts › fails a workbook whose array formulas cover more than 5000000 cells between them with too_many_cells and saves nothing`.

### `transfers/workbook-opened-limit`

If the styles, shared texts, sheets and names of an Excel file would take more than 536870912 bytes of memory to open, then the server MUST end the transfer as `failed` with the error code `workbook_too_big` and save no record.

**Reason:** a few bytes of a file can ask for a style that takes hundreds, and a server on a small machine keeps serving while it reads one.

**Tests:** `compliance/transfers-edges.test.ts › fails a workbook that would take too much memory to open with workbook_too_big and saves nothing`.

### `transfers/workbook-text-limit`

If a tag, the text of a cell or the text of a name in an Excel file is longer than 2097152 bytes as the file writes it, with any tags and comments inside the text, then the server MUST end the transfer as `failed` with the error code `workbook_too_big` and save no record.

**Tests:** `compliance/transfers-edges.test.ts › reads a workbook with a tag or a cell of 2097152 bytes, and fails one with a byte more with workbook_too_big and saves nothing`, `› counts the comments inside the text of a cell or a name of a workbook with the text`.

### `transfers/json-values-limit`

If the cells of a file that go to a field or a column, and the values inside the JSON lists and objects that the text of those cells holds, come to more than 5000000, then the server MUST end the transfer as `failed` with the error code `too_many_cells` and save no record.

**Tests:** `compliance/transfers-edges.test.ts › fails a file whose cells hold more than 5000000 values in their JSON lists with too_many_cells and saves nothing`.

### `transfers/json-file-values-limit`

If the values in a JSON or JSON Lines file, counting each field of a record and each value inside its lists and objects but not the record itself, come to more than 5000000, then the server MUST end the transfer as `failed` with the error code `too_many_cells` and save no record.

**Tests:** `compliance/transfers-edges.test.ts › fails a JSON or JSON Lines file of more than 5000000 values with too_many_cells and saves nothing`.

### `transfers/record-values-limit`

If the cells of one record that go to a field or a column, and the values inside their lists and objects, come to more than 1000000, then the server MUST list that record alone as refused.

**Reason:** a record is sent whole, and the server holds it a few times over while it writes it.

**Tests:** `compliance/transfers-edges.test.ts › saves a record of 1000000 values, and refuses one of a value more alone, from a cell and from a JSON file`.

### `transfers/memory-limit`

If an import and the previews that are open would hold more than 2147483648 bytes in memory between them once the file is read, with what Marfa holds of the records it names, then the server MUST end the transfer as `failed` with the error code `too_much_text` and save no record.

**Reason:** what an import holds can be many times its file, and a server on a small machine keeps serving while it holds a preview.

**Tests:** `compliance/transfers-edges.test.ts › fails an import that would hold more than 2147483648 bytes in memory with too_much_text and saves nothing`.

### `transfers/large-item-unnamed`

While Marfa holds an item under the import's name that no record of the file matches, the server MUST import the file whatever the size of that item.

**Tests:** `compliance/transfers-edges.test.ts › refuses only the record of an item too large to compare, names its key, and imports past one that no record names`.

### `transfers/large-item-refused`

If Marfa's answer that holds the item a record of the file matches, with its tags and, where the import links, the first page of its edges of each type, comes to more than 2000000 values, then the server MUST list that record alone as refused.

**Reason:** a record is compared with the whole item, and what an import holds has a limit.

**Tests:** `compliance/transfers-edges.test.ts › refuses only the record of an item too large to compare, names its key, and imports past one that no record names`.

### `transfers/large-item-reason`

When the server refuses a record because the item it matches is too large to compare, the server MUST name the record's key in the reason.

**Tests:** `compliance/transfers-edges.test.ts › refuses only the record of an item too large to compare, names its key, and imports past one that no record names`.

### `transfers/error-message-cut`

If the message of a transfer's error would be longer than 4000 characters, then the server MUST answer its first 4000 characters and an ellipsis.

**Reason:** a message can quote the file, whose names and texts have no limit of their own.

**Tests:** `compliance/transfers-edges.test.ts › cuts the message of an error to 4000 characters, and counts the columns it has no room to name`.

### `transfers/read-time-limit`

If the server has not fetched and read a file within five minutes, then the server MUST end the transfer as `failed` with the error code `read_too_long` and save no record.

**Reason:** one transfer runs at a time, so a read without end, or a store that sends the file slowly, would hold back every other.

**Tests:** `compliance/transfers-edges.test.ts › fails a file that is not read within the time a read may take with read_too_long, saves nothing and reads the next`, `› fails a file that its store does not send in time with read_too_long`.

### `transfers/workbook-values`

When an Excel cell holds a date, or a formula with a result the file saved, the server MUST read the date as an ISO date and the formula as its saved result.

**Reason:** a person sees the date and the result in the spreadsheet, and the server never runs a formula.

**Tests:** `cli/transfer-files.test.ts › reads an Excel date and a formula's saved result, and refuses an error cell with its reason while it saves the other record`.

### `transfers/workbook-time-exact`

When an Excel cell holds a time, the server MUST read it as the nearest whole millisecond.

**Reason:** a workbook keeps a time as a part of a day, to 15 digits, so few times are held exactly. A millisecond is the most a stored time holds, and those digits place a time within half of one.

**Tests:** `cli/items-transfer.test.ts › reads an Excel time to the millisecond, and a whole second as that second`.

### `transfers/workbook-zeros`

When a whole number in an Excel cell goes to text or to a key, no section of its number format has a condition, and the section for that number holds two or more zeros and otherwise only fixed characters, the server MUST read the number as the text the spreadsheet shows.

**Reason:** a spreadsheet often keeps a postal code or a product code as a number, with its leading zeros only in a format such as `00000` or `000-00-0000`. Without them it is another code, and as a key it finds another record.

**Tests:** `compliance/transfers-edges.test.ts › matches and saves a number by the leading zeros its format shows`, `› previews and saves a number as a format of zeros and fixed characters shows it, and refuses one whose leading zeros it cannot show`.

### `transfers/workbook-digits`

When a number in an Excel cell goes to text or to a key, and its number format is not one that `transfers/workbook-zeros` names and shows no leading zeros, the server MUST read the number as its digits.

**Tests:** `compliance/transfers-edges.test.ts › previews and saves a number as a format of zeros and fixed characters shows it, and refuses one whose leading zeros it cannot show`.

### `transfers/workbook-number`

When a number in an Excel cell goes to a field or a column of numbers, the server MUST read the number itself, whatever its number format shows.

**Tests:** `compliance/transfers-edges.test.ts › gives a number field the number whatever its format shows`.

## Where the file's columns go

Each header of the file goes to the field or column of its name, unless the import's `map` sends it elsewhere or its `skip` leaves it out.

### `transfers/column-unmatched`

If a header of the file goes to no field of the type or column of the table, and the import neither maps nor skips it, then the server MUST end the transfer as `failed` with the error code `invalid_choice` and save no record.

**Reason:** a column that is dropped without a word is data a person thinks was imported.

**Tests:** `cli/transfer-files.test.ts › refuses a column that matches no column of the table until it is mapped or skipped, and names it`.

### `transfers/column-unmatched-named`

If a header of the file goes to no field of the type or column of the table, and the import neither maps nor skips it, then the server MUST name the header in the error's `message`, or count it among those the message has no room to name.

**Tests:** `cli/transfer-files.test.ts › refuses a column that matches no column of the table until it is mapped or skipped, and names it`, `compliance/transfers-edges.test.ts › cuts the message of an error to 4000 characters, and counts the columns it has no room to name`.

### `transfers/map`

Where an import's `map` sends a header to a field or column, the server MUST write the header's values to that field or column.

**Tests:** `cli/transfer-files.test.ts › refuses a column that matches no column of the table until it is mapped or skipped, and names it`.

### `transfers/skip`

Where an import's `skip` names a header, the server MUST write none of the header's values.

**Tests:** `cli/transfer-files.test.ts › refuses a column that matches no column of the table until it is mapped or skipped, and names it`.

### `transfers/skip-shown`

Where an import's `skip` names a header, the server MUST list the header in the preview's `columns` with `to` as `null`.

**Tests:** `cli/transfer-files.test.ts › refuses a column that matches no column of the table until it is mapped or skipped, and names it`.

### `transfers/header-cut`

If a header of the file is longer than 200 characters, then the server MUST show its first 200 characters and an ellipsis in the preview and in the reasons of a record.

**Tests:** `compliance/transfers-edges.test.ts › shows a long header cut in the preview, and maps, skips and matches a column by the header as it is shown`.

### `transfers/header-named-cut`

When an import names a column by a header as the preview shows it cut, and one header of the file alone is cut to that, the server MUST read it as the whole header.

**Reason:** a person picks a column from the preview, which is where an app reads the headers from.

**Tests:** `compliance/transfers-edges.test.ts › shows a long header cut in the preview, and maps, skips and matches a column by the header as it is shown`.

### `transfers/preview-key-cut`

If a record's key is longer than 200 characters, then the server MUST show its first 200 characters and an ellipsis in the preview and in the report.

**Tests:** `compliance/transfers-edges.test.ts › shows a long key and long values cut in the preview and the report, and saves and matches them whole`.

### `transfers/preview-value-cut`

If a text in a preview's `samples` or `changes` is longer than 200 characters, or a list or an object there is longer than 200 characters as JSON, then the server MUST show its first 200 characters and an ellipsis in its place.

**Tests:** `compliance/transfers-edges.test.ts › shows a long key and long values cut in the preview and the report, and saves and matches them whole`.

### `transfers/preview-cut-whole-written`

When an import whose preview shows a key or a value cut is confirmed, the server MUST match by the whole key and save the whole value.

**Tests:** `compliance/transfers-edges.test.ts › shows a long key and long values cut in the preview and the report, and saves and matches them whole`.

### `transfers/preview-size`

If the entries of a preview's `records` or `samples` would come to more than 8388608 bytes of JSON, then the server MUST end that list before the entry that passes it.

**Reason:** a preview is held, stored and answered whole, each time it is read.

**Tests:** `compliance/transfers-edges.test.ts › ends the lists of a preview and a report where they come to 8388608 bytes, and still counts every record`.

### `transfers/report-size`

If the entries of a report's lists of records would come to more than 8388608 bytes of JSON between them, then the server MUST end the lists before the entry that passes it.

**Tests:** `compliance/transfers-edges.test.ts › ends the lists of a preview and a report where they come to 8388608 bytes, and still counts every record`.

### `transfers/new-table-kinds`

When an import makes a new table, the server MUST give each column the kind the import's `kinds` names for its header, and otherwise the first kind every value of the column fits, and `string` where none fits.

**Reason:** a column of codes such as 007 stays text, because reading it as a number would lose its leading zeros.

**Tests:** `cli/transfer-files.test.ts › makes each column of the kind its values fit, or the kind --kind names, and keeps a leading zero`.

### `transfers/new-table-zeros`

When an import that makes a new table reads an Excel number that would go to text as other than its digits, or that `transfers/workbook-zeros-refused` would refuse, the server MUST take the number to fit no kind but `string`.

**Reason:** a column of integers would lose the zeros of a postal code with no notice.

**Tests:** `compliance/transfers-edges.test.ts › makes a new table's column text where a number's format shows leading zeros`.

### `transfers/column-hints`

When an import that makes a new table proposes a text column whose every value reads as a date, the server MUST list the column in the preview's `column_hints` with its header, its column name and the layouts every value fits.

**Reason:** the file may write dates two ways, so the server keeps the column as text until a person names the layout.

**Tests:** `cli/transfer-files.test.ts › says how to make a text column that reads as dates a date column, and makes one under --kind and --date-format`.

## Reading values

### `transfers/value-refused-named`

If a value in the file does not fit the field or column it goes to, then the server MUST name the field or column in the record's reasons.

**Tests:** `cli/transfer-files.test.ts › refuses each record whose value does not fit its column, and says which, while it saves the others`.

### `transfers/value-refused-cut`

When the server quotes a value of the file in a record's reasons, the server MUST quote at most the value's first 200 characters.

**Tests:** `compliance/transfers-edges.test.ts › quotes the first 200 characters of a long value in a record's reasons`.

### `transfers/workbook-refused`

If an Excel cell holds an error, or a formula the file saved no result for, then the server MUST list that record alone as refused.

**Reason:** an error or a result that is not there has no value to store, and a value is never guessed.

**Tests:** `cli/transfer-files.test.ts › reads an Excel date and a formula's saved result, and refuses an error cell with its reason while it saves the other record`.

### `transfers/workbook-refused-named`

If an Excel cell holds an error, or a formula the file saved no result for, then the server MUST name the column and the reason in the record's reasons.

**Tests:** `cli/transfer-files.test.ts › reads an Excel date and a formula's saved result, and refuses an error cell with its reason while it saves the other record`.

### `transfers/workbook-zeros-refused`

If a number in an Excel cell goes to text or to a key, and its number format shows leading zeros in any other way than `transfers/workbook-zeros` names, then the server MUST list that record alone as refused.

**Reason:** the number without its zeros is another code, and a value is never guessed.

**Tests:** `compliance/transfers-edges.test.ts › previews and saves a number as a format of zeros and fixed characters shows it, and refuses one whose leading zeros it cannot show`.

### `transfers/workbook-zeros-named`

If the server refuses a record because of the leading zeros a number format shows, then the server MUST name the column and the reason in the record's reasons.

**Tests:** `compliance/transfers-edges.test.ts › previews and saves a number as a format of zeros and fixed characters shows it, and refuses one whose leading zeros it cannot show`.

### `transfers/workbook-array-refused`

If an Excel file saved no result for an array formula, then the server MUST list as refused each record with a cell that the formula covers and the file holds no value for.

**Reason:** the file names the formula in the first of its cells alone, so the others look empty when they are not.

**Tests:** `compliance/transfers-edges.test.ts › refuses each record that an array formula with no saved result covers, and reads the results of one that saved them`.

### `transfers/workbook-array-first`

If an Excel file saved a result for the first cell of an array formula and holds no other cell that the formula covers, then the server MUST list as refused each record with one of those other cells.

**Reason:** a program that writes the formula without running it can give its first cell a made-up result and leave out the rest, and an empty value would hide that.

**Tests:** `compliance/transfers-edges.test.ts › refuses the records an array formula covers past a first cell that alone has a result, and leaves a blank that the file leaves out beside other results`.

### `transfers/workbook-formula-shown`

When the server names a formula the file saved no result for in a record's reasons, the server MUST show at most the formula's first 200 characters.

**Tests:** `compliance/transfers-edges.test.ts › names a formula with no saved result by its first 200 characters`.

### `transfers/date-two-ways`

If a date in the file reads two ways, then the server MUST list the record as refused unless the import's `date_formats` names how its column writes dates.

**Reason:** 03/04/2026 is the third of April or the fourth of March, and only the person knows which.

**Tests:** `cli/rows-transfer.test.ts › refuses a date that reads two ways, then reads it under a date format`.

### `transfers/blanks-clear`

Where an import sets `blanks` to `clear`, the server MUST clear a value an item or row holds when the file's cell for it is blank, other than an item's own time.

**Tests:** `cli/transfer-files.test.ts › leaves a value a blank cell would clear as it is, unless --blanks clear says to clear it`.

## Finding records again

A `match_key` names the header whose value finds a record again, and a `match_id` the header that holds the ids of existing items or rows. An import of items writes under the source `import:TYPE/NAME` of its `type` and `name`.

### `transfers/keyless-refused`

If an import into a table that already holds rows names no `match_key` and the file has no column of row ids, then the server MUST save no row.

**Reason:** importing the same file twice would otherwise add every record twice.

**Tests:** `cli/transfer-files.test.ts › refuses a file with no key for a table that already holds rows, rather than add every record again`.

### `transfers/key-repeats`

If two records of the file hold the same key, then the server MUST list each of them as refused.

**Reason:** the file does not say which of the two the person means.

**Tests:** `cli/rows-transfer.test.ts › refuses every record whose key repeats in the file, and saves nothing for them`, `cli/items-transfer.test.ts › refuses a name that cannot be a source, and each record whose key repeats in the file`, `compliance/transfers-edges.test.ts › refuses both records of a key that one of them holds beside too many values or a value too large, and leaves what Marfa holds`.

### `transfers/key-repeats-named`

When records of a file hold the same key, the server MUST say in each such record's reason how many records hold the key and name at most five of their positions.

**Reason:** a reason stays short however many records share a key.

**Tests:** `compliance/transfers-limits.test.ts › names how many records repeat a key and at most five of their places`.

### `transfers/key-and-ids`

If an import names both a `match_key` and a `match_id`, then the server MUST end the transfer as `failed` with the error code `invalid_choice` and save no record.

**Tests:** `cli/rows-transfer.test.ts › refuses a key and a column of ids together, and a column of ids for a new table, and saves nothing`.

### `transfers/new-table-keyed`

Where an import that makes a new table names a `match_key`, the server MUST write the file's records into the table it makes.

**Reason:** an import that stops can be run again against the new table, which finds the saved rows by the key.

**Tests:** `cli/rows-transfer.test.ts › makes a new table under a key, and a second run against that table finds its rows by the key`.

### `transfers/new-table-rerun`

When an import runs against a table that an earlier import made under a `match_key`, with the same file, the same key and a `map` for each header that is found by neither the name nor the label of a column, the server MUST find each saved row by its key and change none.

**Reason:** a table's columns are found by name, then by label, and a label holds only the first 100 characters of its header.

**Tests:** `cli/rows-transfer.test.ts › makes a new table under a key, and a second run against that table finds its rows by the key`, `cli/transfer-stops.test.ts › prints the command that runs a stopped import into a new table against the table it made, and a rerun finds the columns by header`, `› names a header too long to be found by its label, so a rerun against the table it made completes the import`.

### `transfers/items-source`

When an import of items with a `type`, a `name` and a `match_key` creates an item, the server MUST write it with the source `import:TYPE/NAME` and the key's value as its source id.

**Reason:** a later import finds the item again by that source and source id. An import source is bound to one type (`items/source-import-type`), so the same name under another type is another source.

**Tests:** `cli/items-transfer.test.ts › imports books under a key and a name twice, and the second time changes nothing`.

### `transfers/items-names-apart`

While two imports of items name different `name`s, the server MUST keep the items of one apart from the items of the other when their keys are alike.

**Reason:** two files from different places can each number their records from 1.

**Tests:** `cli/items-transfer.test.ts › keeps two files that both have an ID of 1 apart under different names, and finds an item again only under its own name`.

### `transfers/items-name-refused`

If an import of items names a `name` that cannot be a source name, then the server MUST end the transfer as `failed` with the error code `invalid_choice` and save no item.

**Tests:** `cli/items-transfer.test.ts › refuses a name that cannot be a source, and each record whose key repeats in the file`.

### `transfers/rerun-unchanged`

If every record of the file already holds what Marfa holds, then the server MUST change nothing.

**Tests:** `cli/rows-transfer.test.ts › imports the same file again and changes nothing`, `cli/items-transfer.test.ts › imports books under a key and a name twice, and the second time changes nothing`.

### `transfers/rerun-counted`

If every record of the file already holds what Marfa holds, and none of `transfers/memory-limit`, `transfers/record-values-limit` and `transfers/large-item-refused` applies, then the server MUST count each record as `unchanged`.

**Tests:** `cli/rows-transfer.test.ts › imports the same file again and changes nothing`, `cli/items-transfer.test.ts › imports books under a key and a name twice, and the second time changes nothing`.

### `transfers/rerun-no-undo`

If every record of the file already holds what Marfa holds, then the server MUST list nothing to undo.

**Tests:** `cli/rows-transfer.test.ts › imports the same file again and changes nothing`, `cli/items-transfer.test.ts › imports books under a key and a name twice, and the second time changes nothing`.

### `transfers/rerun-after-stop`

When an import with a `match_key` runs over the file of an earlier import with the same key that stopped partway, the server MUST write the records the earlier import did not and none a second time.

**Tests:** `cli/transfer-stops.test.ts › cancels the transfer at Ctrl-C after the first write, reports what was saved, and a rerun completes it with no duplicates`.

## Writing what the preview listed

An import cannot prevent three things: two writers adding a row with the same key (`transfers/same-key-added`), a change to a column the import does not write (`transfers/other-column-kept`, `transfers/other-column-unlisted`), and a write a working copy queued while offline, which lands when the copy next syncs, after an import that ran in the meantime, and which the import's report does not include.

### `transfers/confirm-writes`

When the caller confirms a previewed transfer, the server MUST write the records the preview listed and report what it created, updated and left unchanged, with the ids that undo it.

**Tests:** `compliance/transfers.test.ts › writes what the preview listed once confirmed, and reports it with what undoes it`.

### `transfers/request-limit-fitted`

When a confirmed import takes more bytes than `max_request_bytes` or `max_bulk_request_bytes` lets one request hold, the server MUST write each record and each link that is no larger, sent alone, than the lowest limit the import has met for that kind of request since its confirm.

**Reason:** the import's writes are held to both settings as any other writer's are, and the preview said that every record is good.

**Tests:** `compliance/transfers-request-limits.test.ts › saves every item, at a limit its pages fit and at limits far below them`, `› saves every row of a table`, `› saves every item with its link`.

### `transfers/request-limit-lowered`

When the owner lowers `max_request_bytes` or `max_bulk_request_bytes` while an import is writing, the server MUST write each record that fits a request alone under the lower setting.

**Tests:** `compliance/transfers-request-limits.test.ts › saves every record that fits when a limit is lowered between its writes`.

### `transfers/request-limit-record`

If a record of a confirmed import is larger, sent alone, than the lowest limit the import has met for that kind of request since its confirm, then the server MUST list it as failed with that limit and its setting in its `note`.

**Reason:** an import meets a limit when it sends a larger request, and keeps to it until it ends, so a setting raised meanwhile holds from the next import on.

**Tests:** `compliance/transfers-request-limits.test.ts › fails a record larger than a request may be alone, naming the limit and its setting`, `› holds a record to the lowest limit its import met, though the limit is raised before the import ends`.

### `transfers/request-limit-no-repeat`

If an import that names neither a `match_key` nor a `match_id` and whose file has no column of row ids, or that makes a new table, lists a record as failed for a request limit, then the server MUST NOT say in its `note` to import the file again.

**Reason:** a second import would not find the records the first saved, and would save each of them again.

**Tests:** `compliance/transfers-request-limits.test.ts › says to import again only where a second import finds what the first saved`.

### `transfers/request-limit-link`

If a link of a saved record is larger, sent alone, than the lowest limit the import has met for that kind of request since its confirm, then the server MUST list the record under `links_not_written` with that limit and its setting in its `note`.

**Reason:** a report that called the record complete would hide that its link is missing.

**Tests:** `compliance/transfers-request-limits.test.ts › lists a saved record whose link is larger than a request may be, naming the limit and its setting`.

### `transfers/request-limit-lookup`

If the text a record's link names is larger than one lookup may be, then the server MUST list the record as refused in the preview with the limit and its setting in its reasons.

**Tests:** `compliance/transfers-request-limits.test.ts › refuses in the preview a record whose link names more text than a lookup may hold`.

### `transfers/confirm-not-previewed`

If the caller confirms a transfer that is not previewed, then the server MUST answer `409 transfer_not_previewed`.

**Tests:** `compliance/transfers.test.ts › answers 409 transfer_not_previewed to a confirm of a transfer that is not previewed`.

### `transfers/rows-match-key`

When a transfer of rows with a match key runs a second time over the same file, the server MUST change no row and list nothing to undo.

**Tests:** `compliance/transfers.test.ts › changes nothing and lists nothing to undo on a second run of rows with a match key`.

### `transfers/changed-since-preview`

If an item changed after the preview, then the server MUST leave it as it is and list the record as changed since the preview.

**Tests:** `compliance/transfers.test.ts › reports a record that changed after the preview and leaves it as it was`.

### `transfers/blanks`

When a cell of the file is blank and the import does not set `blanks` to `clear`, the server MUST keep the value the item holds.

**Tests:** `compliance/transfers.test.ts › keeps a value a blank cell holds unless the import clears blanks`, `cli/transfer-files.test.ts › leaves a value a blank cell would clear as it is, unless --blanks clear says to clear it`.

### `transfers/short-row-blank`

When a record of a delimited file has fewer cells than the header row has columns, the server MUST read each cell it leaves out as blank.

**Reason:** programs that write a delimited file often drop the empty cells at the end of a row, and a blank cell already has a meaning (`transfers/blanks`).

**Tests:** `compliance/transfers.test.ts › reads the cells a short row leaves out as blank, and refuses a row with more cells than the header names`.

### `transfers/long-row-refused`

If a record of a delimited file has more cells than the header row has columns, then the server MUST list the record as refused and save the others.

**Reason:** a value with no column to go to would be lost without saying so.

**Tests:** `compliance/transfers.test.ts › reads the cells a short row leaves out as blank, and refuses a row with more cells than the header names`.

### `transfers/refused-record`

If a record holds a value its target cannot take, then the server MUST list the record as refused and save the others.

**Tests:** `compliance/transfers.test.ts › lists a record that cannot be written as refused and saves the rest`, `cli/transfer-files.test.ts › refuses each record whose value does not fit its column, and says which, while it saves the others`, `› reads an Excel date and a formula's saved result, and refuses an error cell with its reason while it saves the other record`, `cli/rows-transfer.test.ts › refuses every record whose key repeats in the file, and saves nothing for them`, `cli/items-transfer.test.ts › refuses a name that cannot be a source, and each record whose key repeats in the file`.

### `transfers/all-refused-completed`

If a confirmed import's records are all refused, then the server MUST end the transfer as `completed` with no `error`.

**Reason:** `failed` means the transfer itself stopped, and always carries an error code. A refused record is an outcome of a transfer that ran to its end, so a client that wants to know nothing was saved reads the report.

**Tests:** `compliance/transfers.test.ts › ends an import whose every record is refused as completed with the records listed as refused`.

### `transfers/all-refused-listed`

If a confirmed import's records are all refused, then the server MUST list every record in the report's `refused`, which is a list.

**Tests:** `compliance/transfers.test.ts › ends an import whose every record is refused as completed with the records listed as refused`.

### `transfers/failed-record`

If a write answers with a server failure, then the server MUST list the records it carried as failed and write the records that follow.

**Tests:** `compliance/transfers-pressure.test.ts › lists a record whose write failed on the server as failed and writes the rest`.

### `transfers/rate-limited`

If the server's own request for a transfer is answered `429` with `Retry-After`, then the server MUST wait that long and send it again.

**Tests:** `compliance/transfers-pressure.test.ts › waits out a 429 with Retry-After and saves what it was sent`, `compliance/transfers-pressure.test.ts › waits out a 429 with Retry-After on a page of an export and writes every record`.

### `transfers/rate-limit-cancel`

When a caller cancels a transfer that is waiting out a `429` with `Retry-After` on a read, the server MUST end it as `canceled` without waiting out the rest of the delay.

**Reason:** a wait of a minute that no cancel can cut short would leave a canceled transfer holding the runner.

**Tests:** `compliance/transfers-pressure.test.ts › ends a canceled export that is waiting out a 429 without waiting out the delay`.

### `transfers/new-table`

When a start names a new table with the kinds of its columns, the server MUST create the table with those kinds, write the rows, and report the row batch that undoes them.

**Tests:** `compliance/transfers.test.ts › writes into a new table with the kinds named, and undoes the row batch the report lists`.

### `transfers/row-changed-since`

If a row's value in a column the import writes differs from what the preview read, then the server MUST leave the row as it is.

**Reason:** the person agreed to a change from the value the preview showed, not from a newer one.

**Tests:** `cli/rows-transfer.test.ts › leaves a row edited after the preview as it is, and reports it as changed since the preview`.

### `transfers/row-changed-listed`

If a row's value in a column the import writes differs from what the preview read, then the server MUST list the record under `changed_since_preview`.

**Tests:** `cli/rows-transfer.test.ts › leaves a row edited after the preview as it is, and reports it as changed since the preview`.

### `transfers/other-column-kept`

If a row's value in a column the import does not write is changed after the preview, then the server MUST keep the change.

**Reason:** the import only claims the columns it writes.

**Tests:** `cli/rows-transfer.test.ts › keeps an edit to a column the import does not write, and does not report it`.

### `transfers/other-column-unlisted`

If a row's value in a column the import does not write is changed after the preview, then the server MUST NOT list the record under `changed_since_preview`.

**Tests:** `cli/rows-transfer.test.ts › keeps an edit to a column the import does not write, and does not report it`.

### `transfers/same-key-added`

If another writer adds a row with the import's key after the preview, then the server MUST add the file's row as well.

**Reason:** the server holds no unique key on a column, so two rows with one key can exist.

**Tests:** `cli/rows-transfer.test.ts › adds a second row for a key that another writer added after the preview`.

### `transfers/tags-replace`

When a file sets an item's tags and no writer has changed them since the preview, the server MUST replace the item's tags with the file's.

**Tests:** `cli/items-transfer.test.ts › replaces an item's tags with the file's when nobody tagged the item since the preview`.

### `transfers/tags-guarded`

If another writer changes an item's tags after the preview and the file's tags for the item differ from the tags the preview read, then the server MUST leave the item as it is.

**Reason:** a tag added since the preview is another writer's, which the file never saw.

**Tests:** `cli/items-transfer.test.ts › keeps a tag added after the preview, and reports the item as changed since the preview when the file sets its tags`.

### `transfers/tags-listed`

If another writer changes an item's tags after the preview and the file's tags for the item differ from the tags the preview read, then the server MUST list the record under `changed_since_preview`.

**Tests:** `cli/items-transfer.test.ts › keeps a tag added after the preview, and reports the item as changed since the preview when the file sets its tags`.

### `transfers/tags-same-kept`

If another writer adds a tag to an item after the preview and the file's tags for the item are the tags the preview read, then the server MUST keep the added tag.

**Tests:** `cli/items-transfer.test.ts › keeps a tag added after the preview and still writes the file's other fields when the file leaves the item's tags as the preview read them`.

### `transfers/tags-same-fields`

If another writer adds a tag to an item after the preview and the file's tags for the item are the tags the preview read, then the server MUST write the file's other fields for the item.

**Tests:** `cli/items-transfer.test.ts › keeps a tag added after the preview and still writes the file's other fields when the file leaves the item's tags as the preview read them`.

### `transfers/tags-same-unlisted`

If another writer adds a tag to an item after the preview and the file's tags for the item are the tags the preview read, then the server MUST NOT list the record under `changed_since_preview`.

**Tests:** `cli/items-transfer.test.ts › keeps a tag added after the preview and still writes the file's other fields when the file leaves the item's tags as the preview read them`.

### `transfers/key-taken`

If another writer creates an item under the import's source with a key the preview found no item for, then the server MUST leave that item as it is.

**Reason:** the person agreed to add an item, not to replace one that was not there to read, and two items never share a natural key.

**Tests:** `cli/items-transfer.test.ts › leaves an item another writer made for a key after the preview as it is, and reports the file's record as changed since the preview`.

### `transfers/key-taken-listed`

If another writer creates an item under the import's source with a key the preview found no item for, then the server MUST list the file's record under `changed_since_preview`.

**Tests:** `cli/items-transfer.test.ts › leaves an item another writer made for a key after the preview as it is, and reports the file's record as changed since the preview`.

## An item's own time

### `transfers/time-column`

When a file for an import of items has a header `occurred_at`, or a header the import's `map` sends to `occurred_at`, the server MUST set each item's own time, `occurred_at`, from that column.

**Reason:** an item's own time is not one of its properties, and a type cannot declare a field of that name (`types/field-shadows-item`), so the column is not a field of the type.

**Tests:** `cli/items-transfer.test.ts › reads a column headed occurred_at, or sent there with --map, as the item's own time in UTC and not as a property`.

### `transfers/time-utc`

When the server sets an item's own time from a file, the server MUST store it as an RFC 3339 instant in UTC with milliseconds.

**Tests:** `cli/items-transfer.test.ts › reads a column headed occurred_at, or sent there with --map, as the item's own time in UTC and not as a property`.

### `transfers/time-offset`

When a cell for `occurred_at` holds a date and time with an offset, the server MUST set the item's own time to that instant.

**Tests:** `cli/items-transfer.test.ts › reads a column headed occurred_at, or sent there with --map, as the item's own time in UTC and not as a property`.

### `transfers/time-date-alone`

When a cell for `occurred_at` holds a date alone and the import names a `time_zone`, the server MUST set the item's own time to midnight of that date in the zone.

**Tests:** `cli/items-transfer.test.ts › reads a date alone and a time with no offset in the zone --time-zone names, and refuses them when no zone is named`.

### `transfers/time-zoneless`

When a cell for `occurred_at` holds a date and time with no offset and the import names a `time_zone`, the server MUST read it in that zone.

**Tests:** `cli/items-transfer.test.ts › reads a date alone and a time with no offset in the zone --time-zone names, and refuses them when no zone is named`.

### `transfers/time-zone-missing`

If a cell for `occurred_at` holds a date alone, or a date and time with no offset, and the import names no `time_zone`, then the server MUST list that record as refused.

**Reason:** a time with no zone is a different instant in each place, and only the person knows which.

**Tests:** `cli/items-transfer.test.ts › reads a date alone and a time with no offset in the zone --time-zone names, and refuses them when no zone is named`.

### `transfers/time-date-format`

Where the import's `date_formats` names a layout for the `occurred_at` column, the server MUST read the column's cells in that layout.

**Tests:** `cli/items-transfer.test.ts › reads a date alone under --date-format and the zone, and refuses an occurred_at that reads no way`.

### `transfers/time-unclear`

If a cell for `occurred_at` is not a date or a date and time in a form the server reads, then the server MUST list that record as refused.

**Tests:** `cli/items-transfer.test.ts › reads a date alone under --date-format and the zone, and refuses an occurred_at that reads no way`.

### `transfers/time-unclear-column`

If a cell for `occurred_at` is not a date or a date and time in a form the server reads, then the server MUST name the column in the record's reasons.

**Tests:** `cli/items-transfer.test.ts › reads a date alone under --date-format and the zone, and refuses an occurred_at that reads no way`.

### `transfers/time-workbook`

When an Excel cell for `occurred_at` holds a date, the server MUST read it as that date and time in the zone the import's `time_zone` names.

**Tests:** `cli/items-transfer.test.ts › reads an Excel date as the item's own time in the zone --time-zone names`.

### `transfers/time-blank-kept`

While an import does not set `blanks` to `clear`, the server MUST leave an item's own time as it is when the file's cell for `occurred_at` is blank.

**Tests:** `cli/items-transfer.test.ts › leaves an item's own time as it is when its cell is blank, under --blanks skip and --blanks clear`.

### `transfers/time-blank-clear`

Where an import sets `blanks` to `clear`, the server MUST leave an item's own time as it is when the file's cell for `occurred_at` is blank.

**Reason:** an item always has an own time, so a blank cell has nothing to clear (`transfers/blanks-clear` clears the rest).

**Tests:** `cli/items-transfer.test.ts › leaves an item's own time as it is when its cell is blank, under --blanks skip and --blanks clear`.

### `transfers/time-same-unchanged`

If the file's `occurred_at` for an item is the instant the item holds, however it is written, then the server MUST count the item as unchanged for its time.

**Reason:** `+00:00` and `Z`, or a fraction of a second, name one instant, and a person who exports, edits and imports must not see every item change.

**Tests:** `cli/items-transfer.test.ts › compares an item's own time as an instant, so one written another way is unchanged and a different one is changed`.

### `transfers/time-differs-changed`

If the file's `occurred_at` for an item is another instant than the item holds, then the server MUST count the item as changed.

**Tests:** `cli/items-transfer.test.ts › compares an item's own time as an instant, so one written another way is unchanged and a different one is changed`.

### `transfers/time-differs-written`

If the file's `occurred_at` for an item is another instant than the item holds, then the server MUST write the file's instant.

**Tests:** `cli/items-transfer.test.ts › compares an item's own time as an instant, so one written another way is unchanged and a different one is changed`.

### `transfers/time-stale`

If another writer sets an item's own time after the preview and the file's `occurred_at` for the item is another instant than the preview read, then the server MUST leave the item's own time as the other writer set it.

**Reason:** the file never overwrites a newer time.

**Tests:** `cli/items-transfer.test.ts › keeps an own time set after the preview, and reports the item as changed since the preview when the file sets another time`.

### `transfers/time-stale-listed`

If another writer sets an item's own time after the preview and the file's `occurred_at` for the item is another instant than the preview read, then the server MUST list the record under `changed_since_preview`.

**Tests:** `cli/items-transfer.test.ts › keeps an own time set after the preview, and reports the item as changed since the preview when the file sets another time`.

### `transfers/time-same-kept`

If another writer sets an item's own time after the preview and the file's `occurred_at` for the item is the instant the preview read, then the server MUST keep the time the other writer set.

**Tests:** `cli/items-transfer.test.ts › keeps an own time set after the preview and still writes the file's other fields when the file leaves the time as the preview read it`.

### `transfers/time-same-fields`

If another writer sets an item's own time after the preview and the file's `occurred_at` for the item is the instant the preview read, then the server MUST write the file's other fields for the item.

**Tests:** `cli/items-transfer.test.ts › keeps an own time set after the preview and still writes the file's other fields when the file leaves the time as the preview read it`.

## Linking imported items

An import of items names each link as `HEADER=EDGE_TYPE:TARGET` in `links`. It writes an edge of `EDGE_TYPE` from each record's item to the item its cell under `HEADER` names. `TARGET` is `TYPE`, `TYPE/FIELD` or `import:TYPE/NAME`, and the import's source is `import:TYPE/NAME` of its `type` and `name`.

### `transfers/item-links`

When a start names links, the server MUST write an edge from each imported item to the item its cell names and list the added links in the report.

**Tests:** `compliance/transfers-edges.test.ts › links each imported item to the item its cell names, and reports them`, `cli/items-links.test.ts › links each item to the one its cell names by title, by a field and by a source id, and a second run changes nothing`.

### `transfers/link-type-unregistered`

If a start names a link to a type that is not registered, then the server MUST end the transfer as `failed` with the error code `invalid_import` and a message that names the type, and save no item.

**Tests:** `compliance/transfers-edges.test.ts › fails as invalid_import and names the type`.

### `transfers/link-title`

Where a link names a type alone, the server MUST take a cell to name the item of that type or a type beneath it whose title equals the cell under `items/titles-fold`.

**Tests:** `cli/items-links.test.ts › links each item to the one its cell names by title, by a field and by a source id, and a second run changes nothing`.

### `transfers/link-field`

Where a link names `TYPE/FIELD`, the server MUST take a cell to name the item of that type or a type beneath it whose `FIELD` equals the cell.

**Tests:** `cli/items-links.test.ts › links each item to the one its cell names by title, by a field and by a source id, and a second run changes nothing`.

### `transfers/link-source`

Where a link names `import:TYPE/NAME`, the server MUST take a cell to name the item whose `source_id` under that source equals the cell.

**Tests:** `cli/items-links.test.ts › links each item to the one its cell names by title, by a field and by a source id, and a second run changes nothing`.

### `transfers/link-unfound`

If a record's linking cell names no item, then the server MUST list the record as refused in the preview.

**Reason:** an import never guesses which item was meant, and never makes one.

**Tests:** `cli/items-links.test.ts › refuses a record whose cell names no item or more than one, and saves the others`.

### `transfers/link-several`

If a record's linking cell names more than one item, then the server MUST list the record as refused in the preview.

**Tests:** `cli/items-links.test.ts › refuses a record whose cell names no item or more than one, and saves the others`.

### `transfers/link-preview`

When an import names links, the server MUST list under each previewed record's `links` each link the import would add, move or remove.

**Tests:** `cli/items-links.test.ts › moves or replaces the links it wrote when the file names another item, and leaves an edge it did not write`.

### `transfers/link-mark`

When the server writes a new edge for a link, the server MUST set the edge's `import_source` property to the import's source.

**Reason:** a later import tells the edges it wrote from those a person or another program wrote.

**Tests:** `cli/items-links.test.ts › links each item to the one its cell names by title, by a field and by a source id, and a second run changes nothing`.

### `transfers/link-replaced`

When a record's linking cell names another item than an edge of the linked type that carries the import's source, the server MUST leave no edge of that type from the record's item that carries the import's source and goes to the item named before.

**Tests:** `cli/items-links.test.ts › moves or replaces the links it wrote when the file names another item, and leaves an edge it did not write`.

### `transfers/link-others-kept`

The server MUST NOT change or remove, for a link, an edge whose `import_source` is not the import's source.

**Tests:** `cli/items-links.test.ts › moves or replaces the links it wrote when the file names another item, and leaves an edge it did not write`, `› removes the links it wrote for a blank cell only under --blanks clear`.

### `transfers/link-blank`

While an import does not set `blanks` to `clear`, the server MUST leave a record's links as they are when its linking cell is blank.

**Tests:** `cli/items-links.test.ts › removes the links it wrote for a blank cell only under --blanks clear`.

### `transfers/link-blank-clear`

Where an import sets `blanks` to `clear`, when a record's linking cell is blank, the server MUST remove the edges of the linked type from the record's item that carry the import's source.

**Tests:** `cli/items-links.test.ts › removes the links it wrote for a blank cell only under --blanks clear`.

### `transfers/link-removal-changed`

If an edge that an import is removing for a link changed after the preview, then the server MUST leave the edge.

**Reason:** the removal was decided on what the preview read, and the change is another writer's.

**Tests:** `cli/items-links.test.ts › keeps a link edited after the preview, reports it as changed since the preview and removes the others`.

### `transfers/link-held`

If an edge type lets an item hold one edge, and a record's item holds one that does not carry the import's source and goes to another item than the cell names, then the server MUST list the record as refused in the preview.

**Tests:** `cli/items-links.test.ts › refuses to name another item where an item holds one edge and the import did not write it`.

### `transfers/link-refused`

If a link of a record whose item the import saved is refused, then the server MUST list the record under `links_not_written`.

**Tests:** `cli/items-links.test.ts › reports a link Marfa refuses beside the saved record, exits 1 and prints the command that finishes it`.

## Canceling

### `transfers/cancel-writing`

When the caller cancels a writing transfer, the server MUST send no further write, leave what was saved, and end the transfer as `canceled`.

**Tests:** `compliance/transfers-lifecycle.test.ts › sends no more of a writing transfer and leaves what was saved, then answers a cancel of an ended transfer with it unchanged`, `compliance/transfers-credential.test.ts › is sent when nothing comes during the save, and not sent when a cancel comes during it`.

### `transfers/cancel-previewed`

When the caller cancels a previewed transfer, the server MUST end it as `canceled` and save no item.

**Tests:** `compliance/transfers-lifecycle.test.ts › cancels a previewed transfer without saving anything`.

### `transfers/cancel-reading`

When the caller cancels a transfer while the server reads its file, the server MUST end the transfer as `canceled` and never answer it as `previewed`.

**Tests:** `compliance/transfers-lifecycle.test.ts › ends a transfer canceled while it reads its file, and never answers previewed`.

### `transfers/cancel-fetching`

When the caller cancels a transfer whose file its store has not sent, the server MUST end the transfer as `canceled` without waiting for the file.

**Reason:** one transfer runs at a time, so a slow store would otherwise hold back every other.

**Tests:** `compliance/transfers-edges.test.ts › ends a transfer canceled while its store has not sent the file, and runs the next`.

## Who may use a transfer

Only the credentials the item API accepts, an API key or an app's access token, may hold a transfer. The owner's browser session and the local control socket cannot: the API refuses their item and row writes, so a transfer they started would fail.

A key holds the transfers it starts. An app's access token holds a transfer for its refresh chain: every access token of the chain holds it, whether it was issued before or after the token that started the transfer. A refresh chain ends when it can present no unexpired access token and can refresh no further, which happens when its grant is withdrawn, its refresh token is revoked, a replay of its refresh token ends it, or its grant is narrowed below its scopes.

### `transfers/starter-only`

If a credential reads, confirms or cancels a transfer that neither it nor another access token of its refresh chain started, then the server MUST answer `404`.

**Reason:** a transfer holds the records of a file the starter could read, and nothing says another credential may.

**Tests:** `compliance/transfers-edges.test.ts › answers 404 to another credential that reads, confirms or cancels a transfer, and lets one that maintains the instance cancel it`, `compliance/transfers-credential.test.ts › answers 404 to a token of another refresh chain of the same app that reads, confirms or cancels it`.

### `transfers/chain-holds`

When an access token of the refresh chain whose token started a transfer reads, confirms or cancels the transfer, the server MUST answer it as it answers the token that started the transfer.

**Reason:** an app refreshes its access token about every hour, and an MCP client often sooner, so the token that confirms a preview is often not the one that started it.

**Tests:** `compliance/transfers-credential.test.ts › is read and confirmed by the token a refresh issued after its preview, and completes`.

### `transfers/credential-only`

If the owner's browser session or the local control socket starts a transfer, then the server MUST refuse it with the status, code and message that `POST /items/bulk` answers the same caller.

**Reason:** a transfer sends its writes through the API as the credential that started it, so a caller whose own item writes are refused would only start a transfer that fails.

**Tests:** `compliance/transfers-edges.test.ts › refuses a transfer to the owner's session and the local control socket as it refuses their item writes`.

### `transfers/maintainer-cancels`

Where a credential holds `instance.maintain`, the server MUST let it cancel a transfer another credential started.

**Tests:** `compliance/transfers-edges.test.ts › answers 404 to another credential that reads, confirms or cancels a transfer, and lets one that maintains the instance cancel it`.

### `transfers/maintainer-cancel-status`

When a credential holding `instance.maintain` cancels a transfer that neither it nor another access token of its refresh chain started, the server MUST answer with only the transfer's `id`, `kind`, `phase`, `holder`, `yours`, `created_at`, `updated_at` and `progress`, and the `code` of its `error` when it failed, whether or not the transfer had ended.

**Reason:** a maintainer stops a transfer without seeing the records of a file another credential could read, as the list shows it (`transfers/list-summary`). An error's message can quote the file, so only its code is shown. The counts and the code are how a maintainer learns why a transfer it stopped, or found ended, ended.

**Tests:** `compliance/transfers-edges.test.ts › answers a maintainer's cancel of a transfer it did not start with its status only, also once it has ended`.

### `transfers/records-withheld`

If the key that started a transfer, or the refresh chain whose token started it within the scopes `transfers/chain-scopes` keeps, no longer may read the type the transfer writes or exports, or the item whose table it writes or exports, then the server MUST answer the transfer to that credential without its `preview` and `report`, with only the `code` of its `error`, and with `withheld` set to `true`.

**Reason:** a preview and a report show records Marfa holds, so they are shown only while the holder may still read them, as the file is (`transfers/file-readable`). An error's message can quote the file or a record, so only its code is shown, as to a maintainer (`transfers/maintainer-cancel-status`). The transfer's phase and progress stay readable, so its holder can still follow and cancel it.

**Tests:** `compliance/transfers-edges.test.ts › answers a key narrowed below the type its transfers hold without their preview or report, and with them once it reads the type again`, `compliance/transfers-credential.test.ts › answers a token refreshed without the type no preview, nor after to a wider token of its chain`, `compliance/transfers-edges.test.ts › answers a withheld transfer's error with its code only, and with its message once the key reads the type again`.

### `transfers/export-own-source`

While a plugin's connector key's mapping holds an enabled kind whose `target_type` its type map does not grant read on, when the key exports that type, or a view that lists it, the server MUST write to the file only the items of that type whose `source` is the key's own.

**Reason:** a connector exports the items it wrote. The owner's items that `plugins/reach-owner-read` opens to it are opened so the connector can sync them, not so a copy of them can leave the sync.

**Tests:** `compliance/transfers-export-mapped.test.ts › exports only its own items of the mapped type, by type and by view, never the owner's it lists, where the owner's key exports both`.

### `transfers/records-own-source`

If an export read a type only through its key's mapping, and that key reads that type neither by its type map nor through its mapping for its own source (`plugins/reach-list-own`, `plugins/reach-former-read`), then the server MUST answer the transfer to that key as `transfers/records-withheld` states.

**Reason:** the export holds what the key read through its mapping, so it is shown only while the mapping still reads that type for the key's own source, as a type read by the type map is shown only while the type map reads it.

**Tests:** `compliance/transfers-export-mapped.test.ts › answers its export withheld with no file once the mapping no longer reads the type, and whole again once it does`.

### `transfers/file-own-source`

If a completed export read a type only through its key's mapping, and that key reads that type neither by its type map nor through its mapping for its own source (`plugins/reach-list-own`, `plugins/reach-former-read`), then the server MUST answer `GET /transfers/{id}/file` to that key with `404 transfer_file_not_found`.

**Reason:** a file is a copy of records, so it is given only while its holder may still read them (`transfers/file-readable`).

**Tests:** `compliance/transfers-export-mapped.test.ts › answers its export withheld with no file once the mapping no longer reads the type, and whole again once it does`.

### `transfers/records-unnamed`

If an export names no type, and the credential that holds it may not read a type of an item the export has read, then the server MUST answer the transfer to that credential as `transfers/records-withheld` states.

**Reason:** an export that names no type shows, in its error or report, the types of the items it read and how many of each. They are shown only while the holder may read each of them. An export that has read no item shows none, so it is answered whole.

**Tests:** `compliance/transfers-edges.test.ts › answers a typeless export's error naming its types to a key that reads them, and withheld once the key is narrowed below one`.

### `transfers/records-left-out`

If an export's report counts items it left out of a type, and the credential that holds the export may not read that type, then the server MUST answer the transfer to that credential as `transfers/records-withheld` states.

**Reason:** the report names each type it left out and how many of its items, which shows records Marfa holds.

**Tests:** `compliance/transfers-edges.test.ts › answers an export of a view of one type withheld once its key may not read a type the view also lists`.

### `transfers/chain-scopes`

Where an app's access token started a transfer, the server MUST NOT send a request for the transfer that reaches beyond the scopes of the starting token, of any access token of its refresh chain that has read, confirmed or canceled the transfer or asked for its file, or of the chain's newest access token when the request is sent.

**Reason:** a refresh may narrow a token, and a narrowed token must never lead to writes beyond it. The transfer keeps the narrowest scopes it has seen, so a later, wider token of the chain never widens it again.

**Tests:** `compliance/transfers-credential.test.ts › writes with the scopes of the access token that started it, and a token refreshed to read only writes nothing`, `› writes nothing when a token refreshed to read only confirms it, and writes when confirmed with the scopes it started with`, `› writes nothing once its refresh chain is refreshed to read only while it writes, and writes when released unrefreshed`.

### `transfers/narrowed-at-refresh`

When a refresh issues an access token with fewer scopes than a transfer that the token's chain holds, the server MUST NOT send a request for the transfer beyond that access token's scopes, also after that access token expires and is removed.

**Reason:** the server narrows the transfer's stored scopes in the same write as the refresh, so the transfer never falls back to wider scopes once the narrower token is gone.

**Tests:** `compliance/transfers-credential.test.ts › writes nothing after a refresh to read only, once that token expires and is removed`.

### `transfers/started-under-narrower-token`

When an access token starts a transfer while a newer, live access token of its refresh chain has fewer scopes, the server MUST NOT send a request for the transfer beyond the newer token's scopes, also after the newer token expires and is removed.

**Reason:** a refresh does not end the chain's earlier access tokens, so the server stores the transfer's scopes within the chain's newest live token when the transfer starts, and the transfer never falls back to the earlier token's wider scopes.

**Tests:** `compliance/transfers-credential.test.ts › writes nothing when an earlier token of its chain starts it after a refresh to read only, once the read-only token expires and is removed`.

### `transfers/chain-outlives-token`

While the refresh chain of the access token that started a transfer has not ended, the server MUST go on sending the transfer's requests after that access token expires or is revoked.

**Reason:** the app refreshes to a new token while its grant stands, as a bulk job goes on (`items/job-token-expiry`). The way to stop an app's work is to withdraw its grant or to revoke its refresh token, which ends the grant (`keys-and-oauth/revoke-refresh-token`).

**Tests:** `compliance/transfers-credential.test.ts › completes when the access token that started it expires while it writes, while its refresh chain stands`, `› goes on when only the access token that started it is revoked while it writes`.

### `transfers/credential-revoked`

If the key that started a transfer is revoked or expires, or the refresh chain of the access token that started it ends, while the transfer runs, then the server MUST send no further request for the transfer and end it as `failed` with the error code `credential_revoked`.

**Reason:** a transfer may do no more than a request presenting its credential, and a credential that has ended presents nothing the server accepts.

**Tests:** `compliance/transfers-lifecycle.test.ts › sends nothing more once its key is revoked while it writes, and no other credential reads it`, `compliance/transfers-credential.test.ts › sends nothing once its grant is withdrawn before it reads, and the same import without the withdrawal writes`, `› sends nothing more once its grant is narrowed below its refresh chain while it writes`, `› sends nothing more once its refresh token is revoked while it writes`, `› is not sent when the key that started the transfer is revoked during the save`, `› is not sent when the grant of the app that started the transfer is withdrawn during the save`.

### `transfers/credential-refused`

If the server answers a request of a running transfer `401` or `403` as a whole while the credential that started it still authenticates and the transfer has a further request to send, then the server MUST send no further request for the transfer and end it as `failed` with the error code `credential_refused`.

**Reason:** a credential refused once, such as a key narrowed while the transfer runs, would be refused again, and each further request would act on what the owner has just taken away.

**Tests:** `compliance/transfers-credential.test.ts › sends nothing more and ends credential_refused once its key is narrowed to reach no type, and writes its links when released unnarrowed`.

## Exporting

An export writes a spreadsheet file from what the instance holds. It is started with `POST /transfers` and an `export` in place of an `import`, and it runs through the same queue as an import. It reads records through the same door as an import, as the key or the refresh chain that holds it (`transfers/chain-scopes`). Its file is kept with the transfer and read with `GET /transfers/{id}/file`.

### `transfers/export-starts`

When a caller sends `POST /transfers` with an `export`, the server MUST answer `202` with a transfer of kind `export` that runs without a preview and without a confirm, and ends `completed` with a report.

**Reason:** an export changes nothing, so there is nothing for its owner to confirm.

**Tests:** `compliance/transfers-export.test.ts › writes the items of a type in each format and answers the file with its type and name`.

### `transfers/export-formats`

When an export names the format `csv`, `tsv`, `json` or `jsonl`, the server MUST write the file in that format.

**Tests:** `compliance/transfers-export.test.ts › writes the items of a type in each format and answers the file with its type and name`, `cli/rows-transfer.test.ts › writes each format and reads each back as nothing to change`, `cli/items-transfer.test.ts › writes each format and reads each back as nothing to change`.

### `transfers/export-invalid`

If a start names both an `import` and an `export`, names neither, names the format `xlsx` or another format that is not listed, names more than one selection, or sets `guard_formulas` with a format that is not CSV or TSV, then the server MUST answer `400` and start no transfer.

**Tests:** `compliance/transfers-export.test.ts › answers 400 to an export with no valid format, selection or guard`, `cli/rows-transfer.test.ts › refuses --guard-formulas for JSON and JSON Lines, and writes nothing`, `cli/transfer-files.test.ts › refuses to write a workbook, whether the format or the file name asks for one, and writes nothing`.

### `transfers/export-type`

When an export names a type, the server MUST write the items of that type, and when it also names a filter, only the items the filter matches.

**Tests:** `compliance/transfers-export.test.ts › writes the items of a type in each format and answers the file with its type and name`, `compliance/transfers-export.test.ts › writes the items a filter matches, and a saved view's items in the view's order`.

### `transfers/export-view`

When an export names a saved view, the server MUST write the items of the view in the view's order.

**Tests:** `compliance/transfers-export.test.ts › writes the items a filter matches, and a saved view's items in the view's order`, `cli/items-transfer.test.ts › writes the items a view of one type lists in the view's order, and refuses a view of several types naming them`.

### `transfers/export-view-types`

If the items of a saved view are of more than one type and the export names no type, then the server MUST end the export as `failed` with the error code `invalid_export` naming the types, and keep no file.

**Tests:** `compliance/transfers-export.test.ts › fails an export whose selection holds several types or no type, with no file`, `cli/items-transfer.test.ts › writes the items a view of one type lists in the view's order, and refuses a view of several types naming them`.

### `transfers/export-no-type`

If an export names no type and no item matches its selection, then the server MUST end the export as `failed` with the error code `invalid_export`, and keep no file.

**Reason:** the columns of the file come from a type, and none is known.

**Tests:** `compliance/transfers-export.test.ts › fails an export whose selection holds several types or no type, with no file`.

### `transfers/export-one-type`

If an export names a type whose name contains `*` or `,`, then the server MUST end the export as `failed` with the error code `invalid_export` and keep no file.

**Reason:** an export names one type, and the filter of a list takes wildcards and lists of types that an export does not.

**Tests:** `compliance/transfers-export.test.ts › fails an export that names a wildcard or a list of types, or a type that is not registered, with no file`.

### `transfers/export-type-unknown`

If an export names a type that is not registered, then the server MUST end the export as `failed` with the error code `type_not_found` and keep no file, whatever characters the type's name holds.

**Tests:** `compliance/transfers-export.test.ts › fails an export that names a wildcard or a list of types, or a type that is not registered, with no file`.

### `transfers/export-rows`

When an export names an item and one of its tables, the server MUST write the rows of that table, the row id first and then the columns in their declared order.

**Tests:** `compliance/transfers-export.test.ts › writes the rows of a table`.

### `transfers/export-archived`

When an export selects items by type or filter, the server MUST write archived items.

**Tests:** `compliance/transfers-export.test.ts › writes archived items, leaves the bin out and counts it, and leaves subtypes out and counts them`, `cli/items-transfer.test.ts › writes archived items with the active ones and leaves out items in the bin`.

### `transfers/export-bin-left-out`

When an export selects items by type or filter, the server MUST leave out items in the bin.

**Tests:** `compliance/transfers-export.test.ts › writes archived items, leaves the bin out and counts it, and leaves subtypes out and counts them`, `cli/items-transfer.test.ts › writes archived items with the active ones and leaves out items in the bin`.

### `transfers/export-bin-counted`

When an export leaves out items in the bin, the server MUST count them in the report as `in_bin`.

**Tests:** `compliance/transfers-export.test.ts › writes archived items, leaves the bin out and counts it, and leaves subtypes out and counts them`.

### `transfers/export-bin-of-type`

When an export selects items by a filter and names no type, the server MUST count in `in_bin` only items in the bin of the type the file holds.

**Reason:** the file holds one type, so an item of another type in the bin was never one the export could write.

**Tests:** `compliance/transfers-export.test.ts › counts in the bin only items of the type an export by filter writes`.

### `transfers/export-view-bin`

When an export names a saved view, the server MUST write the items the view lists and report `in_bin` as `0`.

**Reason:** the saved query of a view decides which states it lists, so the export counts no item the view leaves out.

**Tests:** `compliance/transfers-export.test.ts › writes the items a view lists, leaves out an item in the bin and reports none in the bin`.

### `transfers/export-subtypes`

When an export of a type selects items of its subtypes, the server MUST leave those items out of the file and count them in the report by type as `left_out`.

**Reason:** the file has the columns of one type.

**Tests:** `compliance/transfers-export.test.ts › writes archived items, leaves the bin out and counts it, and leaves subtypes out and counts them`.

### `transfers/export-empty`

When an export names a type, or an item and a table, and nothing is selected, the server MUST write a file of the header only, or `[]` for JSON, and end the export as `completed` with no records.

**Tests:** `compliance/transfers-export.test.ts › writes only a header, or an empty list, when nothing is selected`.

### `transfers/export-guard`

When an export of CSV or TSV sets `guard_formulas`, the server MUST write a leading apostrophe before each cell that a spreadsheet may run as a formula, and count those cells in the report as `guarded_cells`.

**Tests:** `compliance/transfers-export.test.ts › guards cells that start as formulas when asked and counts them, and writes them as they are when not`, `cli/rows-transfer.test.ts › counts the cells a spreadsheet may run as formulas, and guards them on request`.

### `transfers/export-formula-counted`

When an export holds cells that a spreadsheet may run as formulas, the server MUST count them in the report as `formula_cells`, whether or not it guards them.

**Tests:** `compliance/transfers-export.test.ts › guards cells that start as formulas when asked and counts them, and writes them as they are when not`, `cli/rows-transfer.test.ts › counts the cells a spreadsheet may run as formulas, and guards them on request`.

### `transfers/export-report`

When an export ends `completed`, the server MUST give a report with the records written, the format, the size of the file in bytes and its file name.

**Tests:** `compliance/transfers-export.test.ts › writes the items of a type in each format and answers the file with its type and name`.

### `transfers/export-progress`

While an export reads, the server MUST give the records read so far as `progress.records`.

**Tests:** `compliance/transfers-export-lifecycle.test.ts › shows the records read while it reads and cancels with no file`.

### `transfers/export-roundtrip`

When a file an export wrote is imported again to the same target, the server MUST find nothing to change, including for values with commas, quotes, line breaks and a leading equals sign.

**Reason:** a person can export, edit in a spreadsheet and import without every record showing as changed.

**Tests:** `compliance/transfers-export.test.ts › reads back as nothing to change, for values with commas, quotes, line breaks and a leading equals sign`, `cli/rows-transfer.test.ts › writes each format and reads each back as nothing to change`, `cli/items-transfer.test.ts › writes each format and reads each back as nothing to change`.

### `transfers/export-columns`

When the server exports rows or items as CSV, the server MUST write the id first, then the columns or fields in their declared order, and for items the tags and then `occurred_at`.

**Tests:** `cli/rows-transfer.test.ts › writes to standard output when no file is named, and the report to standard error`, `cli/items-transfer.test.ts › exports the items of a type to standard output, and the same to a file`.

### `transfers/export-time`

When the server exports items in any format, the server MUST write each item's own time, `occurred_at`, as an RFC 3339 instant in UTC.

**Reason:** an import reads the column back as the same instant, so an exported file imports as unchanged (`transfers/time-same-unchanged`).

**Tests:** `cli/items-transfer.test.ts › writes each format and reads each back as nothing to change`, `› exports the items of a type to standard output, and the same to a file`.

### `transfers/export-filter`

When an export names a filter and no type, and the items the filter matches are all of one type, the server MUST write those items.

**Tests:** `cli/items-transfer.test.ts › writes the items a filter selects, and refuses a filter that reaches several types naming them`.

### `transfers/export-view-filter-refused`

If an export names a view whose items the server refuses to list as `views/items-filter-refused` says, then the server MUST end the export as `failed` with that refusal's message in its `error`.

**Tests:** `compliance/stored-filter-refused.test.ts › says why it refuses a stored filter, for a view's items, its groups and an export of it`.

### `transfers/export-relative-date`

When an export's filter, or the filter of the view it names, holds a relative date, the server MUST count it from today, in the export's `time_zone` or in UTC, when it takes the request.

**Reason:** an export waits in a queue and reads page by page, so its day is the one the person asked on.

**Tests:** `compliance/filter-relative-dates.test.ts › settles the date of an export when it is asked for, of a filter and of a view`.

### `transfers/export-time-zone-rows`

If an export of the rows of a table names a `time_zone`, then the server MUST answer `400 validation_error` naming `time_zone`.

**Reason:** the rows are written as they are, with no filter, so a zone would change nothing.

**Tests:** `compliance/transfers-export.test.ts › answers 400 to an export with no valid format, selection or guard`.

### `transfers/export-filter-hidden`

If an export names a filter and no type, then the server MUST leave out the items of a hidden type (`items/hidden-types`), as a listing with that filter does.

**Reason:** naming a hidden type is how this export asks for those items (`transfers/export-type-hidden`). When only hidden items match, no item matches the selection (`transfers/export-no-type`).

**Tests:** `compliance/transfers-export.test.ts › leaves an app item out of an export by filter alone and writes it when the export names its type`.

### `transfers/export-type-hidden`

When an export names a hidden type exactly, the server MUST write the items of that type.

**Tests:** `compliance/transfers-export.test.ts › leaves an app item out of an export by filter alone and writes it when the export names its type`.

### `transfers/export-filter-types`

If an export names a filter and no type, and the items the filter matches are of more than one type, then the server MUST end the export as `failed` with the error code `invalid_export` naming the types, and keep no file.

**Reason:** a file holds one type's fields, so a mixed selection has no single set of columns.

**Tests:** `cli/items-transfer.test.ts › writes the items a filter selects, and refuses a filter that reaches several types naming them`.

### `transfers/export-view-archived`

When an export names a saved view, the server MUST write an archived item that the view lists.

**Tests:** `cli/items-transfer.test.ts › writes the archived items a view lists and leaves out the states its saved query does not list`.

### `transfers/export-view-states`

When an export names a saved view, the server MUST NOT write an item whose state the view's saved query leaves out.

**Reason:** the saved query decides which states a view lists, so the export adds none.

**Tests:** `cli/items-transfer.test.ts › writes the archived items a view lists and leaves out the states its saved query does not list`.

### `transfers/file-served`

When the key that started a completed export sends `GET /transfers/{id}/file` while it may still read what the file holds, or an access token of the refresh chain whose token started it sends that request while the scopes `transfers/chain-scopes` keeps for that token may still read what the file holds, the server MUST answer the bytes of the file with a `Content-Type` for its format and a `Content-Disposition` that names the file.

**Tests:** `compliance/transfers-export.test.ts › writes the items of a type in each format and answers the file with its type and name`, `compliance/transfers-credential.test.ts › answers its file to the token a refresh issued once the token that started it is revoked`.

### `transfers/file-starter-only`

If a credential sends `GET /transfers/{id}/file` for an export that neither it nor another access token of its refresh chain started, then the server MUST answer `404 transfer_not_found`, even for a credential that may maintain the instance.

**Tests:** `compliance/transfers-export.test.ts › answers the file only to the credential that started the export`, `compliance/transfers-credential.test.ts › answers 404 transfer_not_found to a token of another refresh chain of the same app that asks for its file`.

### `transfers/file-none`

If an export is canceled or fails, or the transfer is an import, or the export is still running, then the server MUST answer `GET /transfers/{id}/file` with `404 transfer_file_not_found`.

**Tests:** `compliance/transfers-export-lifecycle.test.ts › shows the records read while it reads and cancels with no file`, `compliance/transfers-export.test.ts › answers the file only to the credential that started the export`.

### `transfers/file-readable`

If the key that started a completed export, or the refresh chain whose token started it within the scopes `transfers/chain-scopes` keeps, no longer may read the type of the items the file holds, or the item whose table the file holds, then the server MUST answer `GET /transfers/{id}/file` with `404 transfer_file_not_found`.

**Reason:** a file is a copy of records, so it is given only while its holder may still read them, and a token of the chain that asks for it with fewer scopes narrows what the transfer keeps, as a read does.

**Tests:** `compliance/transfers-export.test.ts › answers the file only while the credential that started the export may still read what it holds`, `compliance/transfers-credential.test.ts › answers no file to a token refreshed without the type, nor after to a wider token of its chain`.

### `transfers/file-unreferenced`

When an export's file is not held by an item, the server MUST NOT answer it through `GET /blobs/{hash}`.

**Reason:** `blobs/read-unreferenced` hides a blob that no item holds, and the file belongs to the transfer that wrote it.

**Tests:** `compliance/transfers-export.test.ts › answers the file only to the credential that started the export`.

### `transfers/file-through-transfer`

When an export's file is not held by an item, the server MUST answer it through `GET /transfers/{id}/file`.

**Tests:** `compliance/transfers-export.test.ts › writes the items of a type in each format and answers the file with its type and name`.

### `transfers/file-kept`

While the transfer of a completed export is kept, the server MUST keep the file of the export.

**Reason:** a transfer is kept for 7 days after it ends, so an agent that lost the answer of an export reads the file within that time, with `GET /transfers/{id}/file`.

**Tests:** `compliance/transfers-export-lifecycle.test.ts › keeps the file while its transfer is kept and releases it when the transfer is removed`.

### `transfers/file-released`

When the server removes the transfer of an export, the server MUST release the file of the export to the normal clean-up of blobs.

**Tests:** `compliance/transfers-export-lifecycle.test.ts › keeps the file while its transfer is kept and releases it when the transfer is removed`.

### `transfers/export-canceled`

When a caller cancels an export that is reading, the server MUST end it as `canceled` and keep no file.

**Tests:** `compliance/transfers-export-lifecycle.test.ts › shows the records read while it reads and cancels with no file`.

### `transfers/export-credential-revoked`

If the key that started an export is revoked, or the refresh chain of the access token that started it ends, while it reads, then the server MUST read no more and end the export as `failed` with no file.

**Tests:** `compliance/transfers-export-lifecycle.test.ts › reads no more once its key is revoked, and keeps no file`, `compliance/transfers-credential.test.ts › reads no more once its grant is withdrawn while it reads, and keeps no file`.

### `transfers/export-source-removed`

If the view an export reads is removed while it reads, then the server MUST end the export as `failed` with no file.

**Tests:** `compliance/transfers-export-lifecycle.test.ts › fails an export whose view is removed while it reads, with no file`.

### `transfers/export-table-removed`

If the table an export reads is removed while it reads, then the server MUST end the export as `failed` with no file.

**Tests:** `compliance/transfers-export-lifecycle.test.ts › fails an export whose table is removed while its rows are read, with no file`.

### `transfers/export-stop-failed`

When the server stops while an export reads, the server MUST end the export as `failed` with the error code `server_stopped` and keep no file.

**Tests:** `compliance/transfers-export-lifecycle.test.ts › is failed with server_stopped when the server stops while it reads`.

### `transfers/export-killed`

When the server is killed while an export reads, the server MUST on its next start end the export as `failed` with no file.

**Tests:** `compliance/transfers-export-lifecycle.test.ts › is failed with no file when the server is killed while it reads`.

### `transfers/export-queued`

While another transfer runs, the server MUST leave an export `queued`.

**Tests:** `compliance/transfers-export-lifecycle.test.ts › stays queued behind a running transfer and runs once it ends`.

## How many transfers run and stay open

### `transfers/one-at-a-time`

While a transfer runs, the server MUST leave every other transfer `queued`.

**Tests:** `compliance/transfers-edges.test.ts › keeps a transfer queued while the runner is held on another and reads it once the hold is cleared`.

### `transfers/open-limit`

If four transfers are open, then the server MUST answer a fifth start with `409 transfer_limit_reached`.

**Tests:** `compliance/transfers-lifecycle.test.ts › runs one transfer at a time and leaves the rest queued, and refuses a fifth open transfer with 409 transfer_limit_reached`.

### `transfers/holder-limit`

If the key that starts a transfer, or the refresh chain of the app's access token that starts it, already holds two open transfers, then the server MUST answer the start with `409 transfer_holder_limit_reached` and start no transfer.

**Reason:** the open transfers an instance allows are shared among every key and app.

**Tests:** `compliance/transfers-limits.test.ts › refuses a third open transfer of one key with 409 transfer_holder_limit_reached and admits another key's`, `compliance/transfers-credential.test.ts › counts the transfers of one refresh chain together, whichever of its tokens started them`.

### `transfers/files-limit`

If the files of the open transfers would pass 128 MiB with a new start's file, then the server MUST answer the start with `409 transfer_limit_reached`.

**Reason:** the server keeps each open transfer's file until the transfer ends, so the cap bounds what open transfers hold at once.

**Tests:** `compliance/transfers-lifecycle.test.ts › refuses a start that would take the files of open transfers past 128 MiB with 409 transfer_limit_reached`.

### `transfers/preview-expires`

When a preview has been neither read nor confirmed for 30 minutes, the server MUST end the transfer as `expired` and refuse its confirm.

**Tests:** `compliance/transfers-lifecycle.test.ts › expires a preview nobody confirms or reads for 30 minutes, and refuses its confirm`.

### `transfers/read-keeps-open`

When a caller reads a previewed transfer, the server MUST count the read as use, so that the preview stays open for at least 29 minutes after that read.

**Reason:** a read is counted as use at most once a minute, so that polling a preview writes nothing most of the time. A read inside that minute leaves the preview's end where the earlier read put it.

**Tests:** `compliance/transfers-lifecycle.test.ts › keeps a preview open while it is read`.

## Listing open transfers

`GET /transfers` lists the transfers that are open: every transfer not `completed`, `failed`, `canceled` or `expired`.

### `transfers/list-own`

When a credential lists transfers, the server MUST list each open transfer that the credential, or an access token of its refresh chain, started, and no other.

**Reason:** a transfer holds the records of a file the starter could read, and nothing says another credential may see it (`transfers/starter-only`).

**Tests:** `compliance/transfers-limits.test.ts › lists the open transfers a key started and no other key's, and none that has ended`.

### `transfers/list-maintainer`

Where a credential holds `instance.maintain`, the server MUST list every open transfer.

**Reason:** a maintainer cancels any transfer (`transfers/maintainer-cancels`), so it needs to find the ones that hold the limits.

**Tests:** `compliance/transfers-limits.test.ts › lists every open transfer to a key that maintains the instance, as summaries only`.

### `transfers/list-summary`

When the server lists a transfer, the server MUST NOT include its target, file, preview or report.

**Reason:** a maintainer may see that a transfer is open without seeing the records of a file another credential could read.

**Tests:** `compliance/transfers-limits.test.ts › lists every open transfer to a key that maintains the instance, as summaries only`.

### `transfers/list-open`

The server MUST NOT list a transfer that is `completed`, `failed`, `canceled` or `expired`.

**Tests:** `compliance/transfers-limits.test.ts › lists the open transfers a key started and no other key's, and none that has ended`.

## When the server cannot save

### `transfers/progress-not-saved`

If the server cannot save a writing transfer's progress before a write, then the server MUST send no such write and end the transfer as `failed` with the error code `progress_not_saved` and a report that says why it stopped.

**Reason:** progress saved before a write is what lets a restart list that write's records as unsettled.

**Tests:** `compliance/transfers-lifecycle.test.ts › stops a writing transfer without sending a write whose progress could not be saved, and says why`.

### `transfers/end-not-saved`

If the server cannot save the end of a transfer, then the server MUST keep that transfer open and take no other transfer until the end is saved.

**Reason:** an ended transfer that still counts as open would hold its place against the limits, and a runner that went on would write while the instance reports a transfer still writing.

**Tests:** `compliance/transfers-lifecycle.test.ts › stays open, and no other transfer is taken until its end is saved`.

## When the server stops

### `transfers/stop-writing`

When the server stops while a transfer writes, the server MUST end the transfer as `failed` with the error code `server_stopped` and leave what was saved.

**Tests:** `compliance/transfers-lifecycle.test.ts › is failed with server_stopped when the server stops while it writes, and what was saved stands`.

### `transfers/killed-writing`

When the server is killed while a transfer writes, the server MUST on its next start end the transfer as `failed`, list the records of the request in flight as unsettled, and end a previewed transfer as `expired`.

**Tests:** `compliance/transfers-lifecycle.test.ts › is failed with its in-flight records unsettled when the server is killed while it writes, and a previewed one is expired`.

### `transfers/killed-unread`

When the server stops while a transfer writes and the progress it saved does not read on the next start, the server MUST end the transfer with a report that sets `saved` to `true`, sets `complete` to `false`, sets `stopped`, and holds no count or list of records, and with a `progress` that has no `created`, `updated`, `unchanged`, `refused` or `failed`.

**Reason:** a report or a progress that listed or counted records the server could not read would claim records were not saved, or saved, that it does not know about.

**Tests:** waiting on #4130.

### `transfers/killed-queued`

When the server stops while a confirmed import is queued, the server MUST on its next start end the import as `failed` with the error code `server_stopped` and a report that says nothing was saved and counts every record of the import as not attempted.

**Reason:** a confirmed import that never ran is not an `expired` preview, which `transfers/preview-expires` reserves for a preview nobody confirmed.

**Tests:** `compliance/transfers-lifecycle.test.ts › is failed with server_stopped and nothing saved when the server is killed while it is confirmed and queued`.

### `transfers/killed-reading`

When the server is killed while an import reads its file, the server MUST on its next start end the import as `failed` with the error code `server_stopped` and a report that says nothing was saved.

**Reason:** an import ended `failed` is not read again, and a file that ran the server out of memory would otherwise do it again at every start.

**Tests:** `compliance/transfers-lifecycle.test.ts › is failed with server_stopped and not read again when the server is killed while it reads, and an import not yet read goes on`.

### `transfers/queued-unread-restart`

When the server stops while an import that was not yet read is queued, the server MUST on its next start read that import.

**Tests:** `compliance/transfers-lifecycle.test.ts › is failed with server_stopped and not read again when the server is killed while it reads, and an import not yet read goes on`.

### `transfers/failed-writing`

If an import fails while it writes for a reason the server did not expect, then the server MUST end it as `failed` with the error code `transfer_stopped` and a report that sets `stopped`, sets `complete` to `false` and lists the records of the last write as unsettled.

**Reason:** the last write was sent and its answer was lost, so its records may or may not be saved.

**Tests:** `compliance/transfers-lifecycle.test.ts › ends a transfer failed with its last write unsettled when the server fails while it writes`.

### `transfers/cancel-survives-restart`

When the server stops after a cancel was recorded for a reading or writing transfer, the server MUST on its next start end the transfer as `canceled` without running it again, with what was saved listed, any request that was in flight listed as unsettled, and the rest as not attempted.

**Reason:** a caller whose cancel was answered or awaited was told the transfer would send no more.

**Tests:** `compliance/transfers-lifecycle.test.ts › ends a transfer canceled while it reads, and one canceled while it writes, as canceled when the server is killed before they end`.
