# Tables

What a type declares about the tables an item of it can hold: their names, their columns and how a column totals. A table holds rows, and a row is never an item. This chapter also holds how rows are written, read, announced, undone, searched and linked to.

## Declaring tables

A type declares tables under `tables`, an object keyed by table name. A table has an optional `label`, `description` and `order`, and `columns`, an object keyed by column name. A column has a `type` and optionally a `label`, `description`, `required`, `enum_values`, `format`, `max_length`, `minimum`, `maximum`, `type_constraints`, `adds_up` and `searchable`. A column's `type` is `string`, `email`, `url`, `enum`, `boolean`, `integer`, `number`, `date`, `datetime` or `item`, a column of type `item` holding the ID of an item.

### `tables/declare`

When a caller registers a type that declares a table with columns, the server MUST answer the table and its columns on `GET /types/{id}`.

**Tests:** `compliance/type-tables.test.ts › answers the tables a type declares on a read and a listing`.

### `tables/list`

When a type declares tables, the server MUST answer them on `GET /types` as the type declares them, without those it inherits.

**Reason:** the listing answers each type's own definition, as it does for fields.

**Tests:** `compliance/type-tables.test.ts › answers the tables a type declares on a read and a listing`, `› answers a subtype the tables of its parents and its own`.

### `tables/none`

Where a type declares no table and inherits none, the server MUST answer it without a `tables` member.

**Tests:** `compliance/type-tables.test.ts › answers no tables for a type that declares none`.

### `tables/labels-read`

Where a table or a column declares no `label`, the server MUST answer a label made from its name on `GET /types/{id}`, `due_at` as `Due At`.

**Tests:** `compliance/type-tables.test.ts › answers a label made from its name for a table and a column that declare none on a read`.

### `tables/labels-listed`

Where a table or a column declares no `label`, the server MUST answer it on `GET /types` without a `label`.

**Reason:** the listing answers each type's own definition, as it does for fields.

**Tests:** `compliance/type-tables.test.ts › answers only the declared label for a table and a column in the listing`.

### `tables/defaults`

When a caller sends `POST /types/normalize` a type that declares a column without `required` or `searchable`, the server MUST answer the column with `required` `false` and `searchable` `false`.

**Reason:** a column is searchable only where it says so, unlike a field, so that a table of numbers stays out of full-text search.

**Tests:** `compliance/type-tables.test.ts › writes a column's defaults down when a type is normalized`.

### `tables/bounds`

The server MUST take a type that declares 32 tables, and a table that declares 64 columns.

**Tests:** `compliance/type-tables.test.ts › takes 32 tables and a table of 64 columns, and refuses a 33rd table and a 65th column`.

### `tables/searchable-bound`

The server MUST take a table that marks 8 columns `searchable` `true`.

**Tests:** `compliance/table-rows-search.test.ts › takes a table that marks 8 columns searchable and refuses one that marks 9`.

### `tables/adds-up-kinds`

The server MUST take `sum`, `average`, `min`, `max` and `count` as the `adds_up` of a `number` or `integer` column, `min`, `max` and `count` as that of a `date` or `datetime` column, and `count` as that of a column of any other type.

**Reason:** `count` is the rows that hold a value for the column, so any kind can be counted. A sum or an average of text, or an earliest boolean, would mean nothing.

**Tests:** `compliance/type-tables.test.ts › takes the adds_up each kind of column can`.

### `tables/item-column`

The server MUST take a column of type `item` that names in `type_constraints` the type that declares it, or any registered type, or names none.

**Tests:** `compliance/type-tables.test.ts › refuses an item column that names a type nothing registers, one that is not a type identifier and an empty list, and takes its own type`.

### `tables/searchable-kinds`

The server MUST take `searchable` `true` on a `string`, `email` or `url` column.

**Tests:** `compliance/type-tables.test.ts › refuses searchable on a column that holds no text, and takes it on one that does`.

### `tables/order`

The server MUST take a table that names in `order` one of its own columns of type `datetime`, `number`, `integer` or `string`, required or not.

**Reason:** the server keeps a table's rows in the order of its `order` column, so a page sorted by that column, or one with no `sort` (`tables/rows-default-order`), reads only the rows it answers. The column need not be required: a row written before the column was added has no value, and sorts last under `tables/rows-sort`.

**Tests:** `compliance/type-tables.test.ts › takes an order naming a datetime, number, integer or string column, required or not`.

## Refusing a declaration

Each refusal below answers `400 invalid_schema` with `details.errors` naming the path of each fault, and registers or changes nothing.

### `tables/unknown-key`

If a table or a column names a key it does not define, then the server MUST answer `400 invalid_schema` naming the path of each such key, and in `hint` the key it most likely meant.

**Reason:** a key the server ignored would let a misspelled rule, such as `addsUp`, register as though it held.

**Tests:** `compliance/type-tables.test.ts › refuses an unread key in a table and in a column, naming the key meant`.

### `tables/name-grammar`

If a table or a column is named other than by a lowercase letter and then at most 63 lowercase letters, digits and underscores, then the server MUST answer `400 invalid_schema` naming it.

**Reason:** a name appears in addresses and in commands.

**Tests:** `compliance/type-tables.test.ts › refuses a table or a column whose name is not a lowercase letter then lowercase letters, digits and underscores`.

### `tables/column-kind`

If a column has a `type` that is not one of the column types, including a list, an object, a status and a thumbnail, or has none, then the server MUST answer `400 invalid_schema` naming the column's `type`.

**Reason:** a column holds one plain value, or the ID of an item.

**Tests:** `compliance/type-tables.test.ts › refuses a column of a kind that does not exist or that nests`.

### `tables/columns-required`

If a table declares no `columns`, or declares `columns` that is empty or is not an object, then the server MUST answer `400 invalid_schema` naming the table's `columns`.

**Tests:** `compliance/type-tables.test.ts › refuses a table with no columns`.

### `tables/column-rules`

If a column breaks a rule that a field of its type keeps, in its `enum_values`, `minimum`, `maximum` or `max_length`, or has a `required` that is not `true` or `false`, then the server MUST answer `400 invalid_schema` naming the member.

**Tests:** `compliance/type-tables.test.ts › refuses a column that breaks a rule a field of its kind keeps`.

### `tables/adds-up-refused`

If a column names an `adds_up` that is not `sum`, `average`, `min`, `max` or `count`, or that the type of the column cannot take under `tables/adds-up-kinds`, then the server MUST answer `400 invalid_schema` naming the column's `adds_up`.

**Tests:** `compliance/type-tables.test.ts › refuses an adds_up that is not sum, average, min, max or count, or that the kind of its column cannot take`.

### `tables/searchable-refused`

If a column names a `searchable` that is not `true` or `false`, or `true` on a column of a type other than `string`, `email` or `url`, then the server MUST answer `400 invalid_schema` naming the column's `searchable`.

**Reason:** search indexes text.

**Tests:** `compliance/type-tables.test.ts › refuses searchable on a column that holds no text, and takes it on one that does`.

### `tables/searchable-max`

If a table marks more than 8 columns `searchable` `true`, then the server MUST answer `400 invalid_schema` naming the table's `columns`.

**Reason:** each searchable column of a table is a column of the search index, which holds the text of every row.

**Tests:** `compliance/table-rows-search.test.ts › takes a table that marks 8 columns searchable and refuses one that marks 9`.

### `tables/order-refused`

If a table names an `order` that is not the name of one of its columns of type `datetime`, `number`, `integer` or `string`, then the server MUST answer `400 invalid_schema` naming the table's `order`.

**Tests:** `compliance/type-tables.test.ts › refuses an order that names no column of the table, or a column of another type`.

### `tables/item-unregistered`

If a column's `type_constraints` is empty, is not a list, or holds an entry that is not an identifier of a registered type or of the type that declares the column, then the server MUST answer `400 invalid_schema` naming the column's `type_constraints`.

**Tests:** `compliance/type-tables.test.ts › refuses an item column that names a type nothing registers, one that is not a type identifier and an empty list, and takes its own type`.

### `tables/item-values-refused`

If a column names `type_constraints` and is not of type `item`, or is of type `item` and names `enum_values`, `format`, `max_length`, `minimum` or `maximum`, then the server MUST answer `400 invalid_schema` naming the member.

**Tests:** `compliance/type-tables.test.ts › refuses type_constraints on a column that is not an item, and a value rule on an item column`.

### `tables/too-many`

If a type declares more than 32 tables, or a table declares more than 64 columns, then the server MUST answer `400 invalid_schema` naming the type's `tables` or the table's `columns`.

**Reason:** a table is what an item holds many of, and a narrow one keeps a row small.

**Tests:** `compliance/type-tables.test.ts › takes 32 tables and a table of 64 columns, and refuses a 33rd table and a 65th column`.

## Inheritance

### `tables/inherit`

When a type has a parent, the server MUST answer on `GET /types/{id}` the tables of every type above it together with its own.

**Tests:** `compliance/type-tables.test.ts › answers a subtype the tables of its parents and its own`.

### `tables/inherit-changed`

If a type declares a table of the name of one a type above it declares, with any definition other than that type's as `GET /types/{id}` answers it, then the server MUST answer `400 inheritance_violation` naming the table.

**Reason:** a table is declared once down a chain, so a subtype never holds rows under a shape its parent does not know.

**Tests:** `compliance/type-tables.test.ts › refuses a subtype that declares a table of its parents differently`.

### `tables/inherit-restated`

When a type declares a table exactly as `GET /types/{id}` answers it for a type above it, the server MUST answer the type on `GET /types` without that table.

**Reason:** a type written back as it was read stays what it was.

**Tests:** `compliance/type-tables.test.ts › stores no table again that a subtype restates exactly as a read of its parent gives it`.

### `tables/inherit-gained`

If a replacement of a type would give it a table of the name of one a type below it declares, then the server MUST answer `400 inheritance_violation` naming the table.

**Reason:** a table is declared once down a chain, so a type below that declares it alike holds a second declaration a later change to the table would contradict.

**Tests:** `compliance/type-tables.test.ts › refuses a parent that gains a table a subtype declares`.

### `tables/inherit-reparented`

If a replacement of a type would give it a parent above which a type below it declares a table of the name of one a type above that parent declares, then the server MUST answer `400 inheritance_violation` naming the type's `parent`.

**Reason:** attaching a type under an ancestor is judged against every type below it, as adding a table to it is (`tables/inherit-gained`).

**Tests:** `compliance/type-tables.test.ts › refuses a replacement that gives a type a parent above which a subtype declares a table of the parent's`.

### `tables/inherit-reparented-unchanged`

When the server refuses a replacement under `tables/inherit-reparented`, the server MUST NOT change the type.

**Tests:** `compliance/type-tables.test.ts › changes nothing when it refuses a replacement for the parent it would give a type`.

## Evolving a type's tables without schema.write

### `tables/evolve-free`

When a key holding `metadata.types:write`, without `schema.write`, sends `PUT /types/{id}` for a type registered at run time its map grants write on, the server MUST take a replacement that only adds a table, adds an optional column to a table, names an `order` for a table that names none, or changes a table's or a column's `label` or `description`.

**Reason:** each release of a connector adds tables and columns, and these change no stored row. A new `order` changes only how fast a sorted page is read.

**Tests:** `compliance/type-tables.test.ts › lands a table, an optional column, an order and new labels for a key holding metadata.types:write alone`.

### `tables/evolve-schema-change`

If a key holding `metadata.types:write` and not `schema.write` sends `PUT /types/{id}` for a type registered at run time its map grants write on, removing a table or a column, changing a column's `type` or another member `tables/evolve-free` does not name, adding a required column to a table the type already declares, or changing or removing a table's `order`, then the server MUST answer `403 forbidden`.

**Reason:** a changed or removed column leaves rows that no longer fit, a required column leaves rows without a value, and a changed `order` changes which sorted page is fast for every app that reads the table.

**Tests:** `compliance/type-tables.test.ts › refuses a column's changed kind, a required column, a removed column, a removed table and a changed or removed order to a key without schema.write, listing each`.

### `tables/evolve-refusal-scope`

When the server refuses a replacement under `tables/evolve-schema-change`, the server MUST answer `details.required_scope` `schema.write`.

**Tests:** `compliance/type-tables.test.ts › refuses a column's changed kind, a required column, a removed column, a removed table and a changed or removed order to a key without schema.write, listing each`.

### `tables/evolve-refusal-changes`

When the server refuses a replacement under `tables/evolve-schema-change`, the server MUST answer `details.changes` listing, in sorted order, each change that needs `schema.write`, a table as `tables.<name>`, a column as `tables.<name>.columns.<column>` and an order as `tables.<name>.order`.

**Tests:** `compliance/type-tables.test.ts › refuses a column's changed kind, a required column, a removed column, a removed table and a changed or removed order to a key without schema.write, listing each`.

### `tables/evolve-schema-write`

When a key holding `schema.write` sends `PUT /types/{id}` for a type its map grants write on, the server MUST NOT refuse it under `tables/evolve-schema-change`.

**Tests:** `compliance/type-tables.test.ts › lands every change for a key holding schema.write, and a replacement without tables removes them`.

### `tables/replace-omitted`

When a key holding `schema.write` sends `PUT /types/{id}` without `tables`, the server MUST answer the type without the tables it declared.

**Reason:** a replacement is the whole definition, as for fields.

**Tests:** `compliance/type-tables.test.ts › lands every change for a key holding schema.write, and a replacement without tables removes them`.

## A table a person keeps

An item of `core.table`, or of a type below it, declares its own columns as item data, in its `columns` property, an object keyed by column name that a type's declared table holds in the same shape. The type declares no table. The item's columns are judged by the rules a declared table's columns are, so one validator serves both.

### `tables/own-type`

The server MUST ship `core.table`, with `title` and `columns` required, `description` optional, `columns` an object, and no `tables` of its own.

**Reason:** the person defines the columns, so they are item data, never part of the type.

**Tests:** `compliance/table-own-columns.test.ts › ships core.table with its columns as a required object and declares no table`.

### `tables/own-columns-taken`

When a caller creates or updates an item of `core.table`, or of a type below it, with `columns` that a table a type declares would take under `tables/declare`, `tables/adds-up-kinds`, `tables/item-column` and `tables/searchable-kinds`, the server MUST take the item and answer its `columns` as written.

**Tests:** `compliance/table-own-columns.test.ts › takes the columns a declared table takes, on a create, an update and a subtype`.

### `tables/own-columns-bounds`

The server MUST take an item of `core.table` whose `columns` names 64 columns.

**Tests:** `compliance/table-own-columns.test.ts › takes 64 columns and refuses a 65th`.

### `tables/own-columns-refused`

If a caller creates or updates an item of `core.table`, or of a type below it, with `columns` that break `tables/unknown-key`, `tables/name-grammar`, `tables/column-kind`, `tables/column-rules`, `tables/adds-up-refused`, `tables/searchable-refused`, `tables/item-unregistered`, `tables/item-values-refused` or `tables/too-many`, then the server MUST answer `400 invalid_properties` naming in `details.errors` the path of each fault under `/columns`, except as `tables/own-columns-enum-values-kept` allows.

**Tests:** `compliance/table-own-columns.test.ts › refuses the columns a declared table would refuse, naming each fault under columns`, `› takes 64 columns and refuses a 65th`, `› refuses enum_values on a column that is new or changed and not an enum, and takes the columns an item keeps`.

### `tables/own-columns-enum-values-kept`

When a caller updates an item of `core.table`, or of a type below it, with `columns` in which a column names `enum_values` on a `type` that is neither `enum` nor an `array` whose `items_type` is `enum`, and the column has the `type` and the `enum_values` the item's held `columns` give it, the server MUST NOT refuse the write for that column under `tables/column-rules`.

**Reason:** the columns of an item written before `tables/column-rules` named the list are data a person made, so a write that keeps them is not refused for them. A column the write adds, or whose `type` or `enum_values` it changes, is refused.

**Tests:** `compliance/table-own-columns.test.ts › refuses enum_values on a column that is new or changed and not an enum, and takes the columns an item keeps`.

### `tables/own-columns-required`

If a caller creates or updates an item of `core.table`, or of a type below it, so that its `columns` is missing, is not an object or names no column, then the server MUST answer `400 invalid_properties` naming `columns`.

**Reason:** a table with no column holds no row (`tables/columns-required`).

**Tests:** `compliance/table-own-columns.test.ts › refuses columns that are missing, cleared, empty, null or not an object`.

### `tables/own-order`

While an item of `core.table`, or of a type below it that declares no `order` field, holds in its `order` property the name of one of its own columns of type `datetime`, `number`, `integer` or `string`, the server MUST answer a read of its table's rows that names no `sort` as it answers `sort` naming `values.<order>` (`tables/rows-default-order`).

**Reason:** a person chooses the order their rows read in, and every app reads the same one. The standard way to keep an order a person drags is a `string` column of fractional sort keys (`tables/rows-sort-text`), so a move writes one row. With no `order`, rows read by `id` (`tables/rows-page`), which for the UUIDv7 IDs the server makes is the order they were created in (`tables/rows-id-minted`). A row number an app shows is a position, so no column holds it.

**Tests:** `compliance/table-own-order.test.ts › reads the rows of an item's own table in the order of the column it names, on a create, an update and a subtype`, `› moves one row between two others by writing its sort key alone`.

### `tables/own-order-column`

If a write that names `order` or `columns` would leave an item of `core.table`, or of a type below it that declares no `order` field, with an `order` that is neither `null` nor the name of one of its columns of type `datetime`, `number`, `integer` or `string`, then the server MUST answer `400 invalid_properties` naming `/order` in `details.errors`.

**Reason:** the server refuses an order it could not keep rather than ignore it. A write that removes the column that is the order, or changes it to a type that orders nothing, therefore names another `order` in the same write, or removes `order` with `clear_properties` (`items/update-clear`). So does a write of `columns` that would leave a stored value under `tables/own-order-stored` naming no such column.

**Tests:** `compliance/table-own-order.test.ts › refuses an order that names no column of the item, or a column of another type`, `› refuses removing or retyping the column that is the order, unless the same write names another or none`, `compliance/table-own-restore.test.ts › keeps a stored order that names no column through export and restore, reading rows as they were made`.

### `tables/own-order-stored`

While an item of `core.table`, or of a type below it that declares no `order` field, holds in its `order` property a value that is neither `null` nor the name of one of its columns of type `datetime`, `number`, `integer` or `string`, the server MUST answer a read of its table's rows as it answers a read of a table that names no `order` (`tables/rows-page`).

**Reason:** an item can come to hold such a value with no write of the item, as when its type is deleted with `force=true` and registered again under `core.table`. The value is something a person stored and is not an order, so the server keeps it and reads past it.

**Tests:** `compliance/table-own-restore.test.ts › keeps a stored order that names no column through export and restore, reading rows as they were made`.

### `tables/own-order-type-field`

While a type below `core.table` declares an `order` field, the server MUST NOT order the rows of an item of the type's own table by that property.

**Reason:** the field is the type's own, with its own meaning.

**Tests:** `compliance/table-own-order.test.ts › leaves the order property of a type that declares it as a field to that type`.

### `tables/own-order-free`

When a key without `schema.write` that may write an item of `core.table` updates it to name another of its columns in `order`, or to remove `order`, the server MUST take the update.

**Reason:** the order is the person's choice of how their table reads, and no row changes with it.

**Tests:** `compliance/table-own-order.test.ts › lets a key without schema.write name, change and clear the order`.

### `tables/own-order-strict`

Where a key's strict mode covers `core.table`, the server MUST NOT refuse an item of `core.table` for naming `order`.

**Reason:** `order` is a property Marfa reads, not one the type declares.

**Tests:** `compliance/table-own-order.test.ts › takes an order from a key in strict mode, which refuses another undeclared property`.

### `tables/own-columns-unchanged`

When the server refuses a write under `tables/own-columns-refused`, `tables/own-columns-required` or `tables/own-order-column`, the server MUST NOT create or change the item.

**Tests:** `compliance/table-own-columns.test.ts › refuses the columns a declared table would refuse, naming each fault under columns`, `› refuses columns that are missing, cleared, empty, null or not an object`, `compliance/table-own-order.test.ts › refuses an order that names no column of the item, or a column of another type`.

### `tables/own-evolve-free`

When a key without `schema.write` that may write an item of `core.table` updates its `columns` so that they only add an optional column, change a column's `label` or `description`, or reorder the columns, the server MUST take the update.

**Reason:** these change no stored row, as for a declared table (`tables/evolve-free`).

**Tests:** `compliance/table-own-columns.test.ts › lands an added optional column, new labels and a new order for a key without schema.write`.

### `tables/own-evolve-schema-change`

If a key without `schema.write` that may write an item of `core.table` updates its `columns` so that they remove a column, change a column's `type` or another member `tables/own-evolve-free` does not name, or add a required column, then the server MUST answer `403 forbidden`.

**Reason:** a changed or removed column leaves rows that no longer fit, and a required column leaves rows without a value (`tables/evolve-schema-change`).

**Tests:** `compliance/table-own-columns.test.ts › refuses a removed column, a changed kind and a required column to a key without schema.write, listing each and changing nothing`.

### `tables/own-evolve-refusal-scope`

When the server refuses an update under `tables/own-evolve-schema-change` or `tables/retype-schema-change`, the server MUST answer `details.required_scope` `schema.write`.

**Tests:** `compliance/table-own-columns.test.ts › refuses a removed column, a changed kind and a required column to a key without schema.write, listing each and changing nothing`, `› refuses a retype that reshapes a table the item has before and after to a key without schema.write, listing each and changing nothing`.

### `tables/own-evolve-refusal-changes`

When the server refuses an update under `tables/own-evolve-schema-change`, the server MUST answer `details.changes` listing, in sorted order, each column that needs `schema.write`, as `columns.<column>`.

**Tests:** `compliance/table-own-columns.test.ts › refuses a removed column, a changed kind and a required column to a key without schema.write, listing each and changing nothing`.

### `tables/own-evolve-schema-write`

When a key holding `schema.write` updates the `columns` of an item of `core.table` that it may write, the server MUST NOT refuse the update under `tables/own-evolve-schema-change`.

**Tests:** `compliance/table-own-columns.test.ts › lands a removed column, a changed kind and a required column for a key holding schema.write`.

### `tables/retype-schema-change`

If a key without `schema.write` retypes an item, and a table the item has both before and after the retype, whether its type declares it or the item keeps it under `tables/own-table-listed`, would remove a column, change a column's `type` or another member `tables/own-evolve-free` does not name, or add a required column, then the server MUST answer `403 forbidden`.

**Reason:** a retype changes the columns a table's rows are judged by, as a change to the columns does (`tables/own-evolve-schema-change`), so moving an item through another type never reshapes its table without `schema.write`.

**Tests:** `compliance/table-own-columns.test.ts › refuses a retype that reshapes a table the item has before and after to a key without schema.write, listing each and changing nothing`.

### `tables/retype-refusal-changes`

When the server refuses a retype under `tables/retype-schema-change`, the server MUST answer `details.changes` listing, in sorted order, each column that needs `schema.write`, as `columns.<column>` where the item keeps the table after the retype, and as `tables.<table>.columns.<column>` where its type declares it.

**Tests:** `compliance/table-own-columns.test.ts › refuses a retype that reshapes a table the item has before and after to a key without schema.write, listing each and changing nothing`.

### `tables/retype-schema-write`

When a key holding `schema.write` retypes an item that it may write, the server MUST NOT refuse the retype under `tables/retype-schema-change`.

**Tests:** `compliance/table-own-columns.test.ts › lands a retype that reshapes a table the item has before and after for a key holding schema.write`.

## Archives and tools

### `tables/archive`

The server MUST carry the `tables` a type declares in the `type` line of the archive that `GET /export` writes for it, without the tables it inherits.

**Tests:** `compliance/type-tables.test.ts › carries a type's tables in an archive and registers them when the archive is restored`.

### `tables/restore`

When `POST /restore` reads a `type` line that declares tables, the server MUST register the type with them.

**Tests:** `compliance/type-tables.test.ts › carries a type's tables in an archive and registers them when the archive is restored`, `› restores a subtype whose type line restates a table of its parent (reversed: %s)`.

### `tables/restore-unregistered`

When `POST /restore` reads a `type` line that declares a table with a column whose `type_constraints` names a type that is not registered once the archive's own types are, the server MUST register the type with the table as the archive holds it.

**Reason:** a forced delete keeps the columns that name the deleted type (`tables/delete-constrained`), so an export carries them, and a backup that its own instance cannot restore is no backup.

**Tests:** `compliance/type-tables.test.ts › restores a type whose table names a type deleted with force`.

### `tables/own-restore-columns`

If `POST /restore` names an item of `core.table`, or of a type below it, whose `columns` break a rule `tables/own-columns-refused` names other than `tables/item-unregistered` naming a type that is not registered, and other than `enum_values` on a column that is not an enum, then the server MUST answer `400 invalid_properties` naming the path of the fault under `properties.columns` in `details.field`.

**Reason:** the item's rows are judged by its columns, so an archive cannot bring in columns a write would refuse. A list an older server took on a column that does not check it comes back as the archive holds it (`types/enum-values-restored`).

**Tests:** `compliance/table-own-restore.test.ts › refuses an item of a type below core.table whose columns a table cannot take, naming the column`, `› refuses a restored item of core.table whose column has an empty type_constraints, naming it`, `› restores an item whose column names enum_values on a column that is not an enum as the archive holds it`.

### `tables/own-export-order`

When `GET /export?format=archive` takes an item that holds a value under `tables/own-order-stored`, the server MUST answer the archive with the item's `order` as the item holds it.

**Reason:** the value is not an order, so it is no ground to refuse the export of everything an instance holds.

**Tests:** `compliance/table-own-restore.test.ts › restores an item's order with its table, and an order of core.table that names no column as the archive holds it`, `› keeps a stored order that names no column through export and restore, reading rows as they were made`.

### `tables/own-restore-order`

When `POST /restore` names an item of `core.table`, or of a type below it that declares no `order` field, the server MUST store the item's `order` as the archive holds it, also where it is not the name of one of the item's columns of type `datetime`, `number`, `integer` or `string`.

**Reason:** an export carries such a value (`tables/own-export-order`), and a backup that its own instance cannot restore is no backup. A later write that sets one is still refused (`tables/own-order-column`).

**Tests:** `compliance/table-own-restore.test.ts › restores an item's order with its table, and an order of core.table that names no column as the archive holds it`, `› keeps a stored order that names no column through export and restore, reading rows as they were made`.

### `tables/own-restore-unregistered`

When `POST /restore` names an item of `core.table`, or of a type below it, with a column whose `type_constraints` names a type that is not registered once the archive's own types are, the server MUST store the item's `columns` as the archive holds them.

**Reason:** a forced delete keeps the columns that name the deleted type (`tables/own-delete-constrained`), so an export carries them, and a backup that its own instance cannot restore is no backup.

**Tests:** `compliance/table-own-restore.test.ts › exports and restores an item of core.table whose column names a type deleted with force`.

### `tables/save-type-register`

When a caller sends `marfa_save_type` with `action` `register` and `tables`, the server MUST register the type with them.

**Tests:** `compliance/type-tables.test.ts › registers a type with tables through marfa_save_type, and refuses a table the server refuses`.

### `tables/save-type-change`

When a caller sends `marfa_save_type` with `action` `change` and `tables`, the server MUST replace each table the call names, remove each it names as `null` and leave the rest.

**Tests:** `compliance/type-tables.test.ts › changes a type's tables through marfa_save_type, replacing a table by name, removing one with null and leaving the rest`.

## Rows

An item of a type that declares a table holds rows in it. A row is `{ "id", "values", "updated_at", "version" }`: `id` is a UUIDv7, `values` an object keyed by column name holding the row's values, `updated_at` when the row last changed, and `version` the whole number that names the state the row is in (`tables/row-version`). A row has no tags, edges or history of its own, and is never an item. The doors are under the item: `GET /items/{id}/tables`, `GET` and `POST /items/{id}/tables/{table}/rows`, `GET /items/{id}/tables/{table}/rows/{row}` and `GET /items/{id}/tables/{table}/totals`.

## Writing rows

`POST /items/{id}/tables/{table}/rows` takes a batch, `{ "operations": [...] }`, for one table of one item. An operation is `{ "op": "put", "id"?, "values" }`, which creates or replaces a whole row, `{ "op": "patch", "id", "values" }`, which sets the columns it names, or `{ "op": "delete", "id", "version"? }`. A `put`, a `patch` or a `delete` may name `version` and `fingerprint`, the row its writer read (`tables/rows-write-version`, `tables/rows-delete-version`). Each refusal below names in `details.operation` the index of the operation it refuses.

### `tables/rows-write`

When a caller sends `POST /items/{id}/tables/{table}/rows` with operations that all hold, the server MUST answer `200` with `results` holding, for each operation in order, the row's `id` and its `outcome`.

**Tests:** `compliance/table-rows.test.ts › creates, replaces, patches and deletes rows in one batch, answering each in order`.

### `tables/rows-put-create`

When a `put` names no `id`, or an `id` no row of the table holds, the server MUST create the row with the values it sends.

**Tests:** `compliance/table-rows.test.ts › keeps the id a client sends for a new row`.

### `tables/rows-put-created`

When a `put` creates a row, the server MUST answer its outcome `created`.

**Tests:** `compliance/table-rows.test.ts › creates, replaces, patches and deletes rows in one batch, answering each in order`.

### `tables/rows-id-minted`

When a `put` names no `id`, the server MUST give the row a new UUIDv7 as its `id`.

**Tests:** `compliance/table-rows.test.ts › creates, replaces, patches and deletes rows in one batch, answering each in order`.

### `tables/rows-id-refused`

If an operation names an `id` that is not a UUIDv7 in lowercase, then the server MUST answer `400 validation_error` naming `operations.<index>.id`.

**Tests:** `compliance/table-rows.test.ts › refuses a row id that is not a UUID and an operation it does not know`.

### `tables/rows-op-refused`

If an operation's `op` is not `put`, `patch` or `delete`, or a `patch` or `delete` names no `id`, then the server MUST answer `400 validation_error` naming the member.

**Tests:** `compliance/table-rows.test.ts › refuses a row id that is not a UUID and an operation it does not know`.

### `tables/rows-op-member-refused`

If an operation names a member other than `op`, `id`, `values`, `expect`, `version` and `fingerprint`, or a `delete` names `values`, then the server MUST answer `400 validation_error` naming `operations.<index>.<member>`.

**Reason:** a member the server would not read asks for something the write would not do. A writer that must not overwrite a state it has not seen names the row's version and fingerprint (`tables/rows-write-version`), or the values it read in a patch's `expect` (`tables/rows-expect-changed`).

**Tests:** `compliance/table-rows.test.ts › refuses an operation with a member it does not take, or a delete that sends values`.

### `tables/rows-values-refused`

If a `put` or `patch` sends no `values`, or `values` that is not an object, then the server MUST answer `400 validation_error` naming `operations.<index>.values`.

**Tests:** `compliance/table-rows.test.ts › refuses a put or patch whose values is missing or not an object`.

### `tables/rows-put-replace`

When a `put` names the `id` of a row the table holds and sends values other than those it holds, the server MUST replace the row's values with those it sends and those `tables/rows-withheld-put-kept` keeps.

**Reason:** a `put` is the whole row, so a column it leaves out is cleared, unless the writing key may not see its value.

**Tests:** `compliance/table-rows.test.ts › creates, replaces, patches and deletes rows in one batch, answering each in order`.

### `tables/rows-put-replaced`

When a `put` replaces a row's values, the server MUST answer its outcome `replaced`.

**Tests:** `compliance/table-rows.test.ts › creates, replaces, patches and deletes rows in one batch, answering each in order`.

### `tables/rows-put-null`

When a `put` sends `null` for a column, the server MUST hold the row without a value for the column.

**Reason:** a row holds no `null`, so a `put` that names a column as `null` and one that leaves it out write the same row.

**Tests:** `compliance/table-rows.test.ts › holds a column a put sends as null as one it leaves out`.

### `tables/rows-put-repeat`

When the values a `put` would leave in the row it names are the values the row holds, a number being the same when it reads as the same value, the server MUST leave the row as it is, its `updated_at` included.

**Reason:** a connector sends the same rows again after a lost answer, and the second send changes nothing and announces nothing. It may write a number another way (`1` for `1.0`), which no reader of the row can tell apart.

**Tests:** `compliance/table-rows.test.ts › takes a put sent twice as one row, the second unchanged`, `› keeps a value the key may not read in each column a put leaves out`, `› leaves a stored 1.0 as it is for a put or a patch of 1, answering unchanged`, `› leaves a stored 1 as it is for a put or a patch of 1.0 or 1e0, answering unchanged`.

### `tables/rows-put-unchanged`

When a `put` leaves a row as it is, the server MUST answer its outcome `unchanged`.

**Tests:** `compliance/table-rows.test.ts › takes a put sent twice as one row, the second unchanged`.

### `tables/rows-patch`

When a `patch` names a row the table holds, the server MUST set each column the `patch` names to the value it sends.

**Tests:** `compliance/table-rows.test.ts › patches only the columns it names`.

### `tables/rows-patch-keep`

When a `patch` names a row the table holds, the server MUST keep each column the `patch` does not name as it is.

**Reason:** two writers that change different columns of one row both land.

**Tests:** `compliance/table-rows.test.ts › patches only the columns it names`.

### `tables/rows-later-write-wins`

When a batch sets a column of a row that an earlier batch set, the server MUST keep the value of the later batch.

**Reason:** the server compares a write with what its writer last read only where the operation names `expect` (`tables/rows-expect-changed`). Otherwise the earlier value stays only in the batch's change log (`tables/undo`), and only the writing device judges whether its write replaced a value it had not seen (`queue-and-verdicts/rows-conflicted`).

**Tests:** `compliance/table-rows.test.ts › keeps the later of two batches' values for a column, answering the later batch as it answers any other`.

### `tables/rows-overwrite-unflagged`

When a batch replaces a value an earlier batch set, the server MUST answer the batch with the members and results it gives a batch that replaced nothing, and name no clash.

**Reason:** nobody but the writing device is told that a write replaced another writer's value. A writer that names `expect` is refused instead of replacing it (`tables/rows-expect-changed`).

**Tests:** `compliance/table-rows.test.ts › keeps the later of two batches' values for a column, answering the later batch as it answers any other`.

### `tables/rows-patch-patched`

When a `patch` changes a row's values, the server MUST answer its outcome `patched`.

**Tests:** `compliance/table-rows.test.ts › creates, replaces, patches and deletes rows in one batch, answering each in order`.

### `tables/rows-patch-same`

When every column a `patch` names already holds the value it sends, a number being the same when it reads as the same value, or holds no value where it sends `null`, the server MUST leave the row as it is, its `updated_at` included.

**Reason:** a patch sent again after a lost answer changes nothing, whichever way it writes a number.

**Tests:** `compliance/table-rows.test.ts › leaves a row a patch would not change as it is, answering unchanged`, `› leaves a stored 1.0 as it is for a put or a patch of 1, answering unchanged`, `› leaves a stored 1 as it is for a put or a patch of 1.0 or 1e0, answering unchanged`.

### `tables/rows-patch-unchanged`

When a `patch` leaves a row as it is, the server MUST answer its outcome `unchanged`.

**Tests:** `compliance/table-rows.test.ts › leaves a row a patch would not change as it is, answering unchanged`.

### `tables/rows-patch-clear`

When a `patch` sends `null` for a column, the server MUST remove the row's value for the column.

**Tests:** `compliance/table-rows.test.ts › patches only the columns it names`.

### `tables/rows-values-order`

When the server answers a row without the value of a column that a `patch` cleared, or that it withholds from the credential, the server MUST keep the row's other values in their order.

**Tests:** `compliance/table-rows.test.ts › keeps the order of a row's other values when a patch clears one`, `compliance/table-rows-events.test.ts › withholds an item column's id from a stream that may not read the item`.

### `tables/rows-patch-missing`

If a `patch` names a row the table does not hold, then the server MUST answer `404 row_not_found`.

**Reason:** a `patch` that names `expect` is answered the same, so a writer learns that the row it read was deleted.

**Tests:** `compliance/table-rows.test.ts › refuses a patch of a row the table does not hold, and writes nothing of its batch`, `compliance/table-rows-expect.test.ts › answers a patch with expect of a row deleted since it was read row_not_found, and a delete absent`.

### `tables/rows-delete`

When a `delete` names a row the table holds, the server MUST remove the row.

**Tests:** `compliance/table-rows.test.ts › creates, replaces, patches and deletes rows in one batch, answering each in order`.

### `tables/rows-deleted`

When a `delete` removes a row, the server MUST answer its outcome `deleted`.

**Tests:** `compliance/table-rows.test.ts › creates, replaces, patches and deletes rows in one batch, answering each in order`.

### `tables/rows-delete-absent`

When a `delete` names a row the table does not hold, the server MUST answer its outcome `absent`.

**Reason:** the row is gone either way, so a repeated delete is acknowledged.

**Tests:** `compliance/table-rows.test.ts › acknowledges a delete of a row the table does not hold`.

### `tables/rows-expect`

When a `patch` or a `delete` names `expect`, an object that maps column names to values, and each column it names holds the value it names, the server MUST apply the operation as it applies one that names no `expect`.

**Reason:** a writer that read a row, such as an import that showed a person what it would replace, names the values it read, so its write lands only on the row it showed.

**Tests:** `compliance/table-rows-expect.test.ts › applies a patch and a delete whose expect still holds`.

### `tables/rows-expect-changed`

If a `patch` or a `delete` names in `expect` a column whose value in the row differs from the value `expect` names, then the server MUST answer `409 row_changed` naming the operation in `details.rows` as `tables/rows-changed-rows` gives, with `details.operation` naming the first operation it refuses and, where that is this operation, `details.row` holding the row's `id` and, in `values`, its value now of each column `expect` names, `null` where it holds none.

**Reason:** the server compares a number by the value it reads as, so `1` in `expect` holds for a stored `1.0`, and refuses the batch whole (`tables/rows-all-or-none`). The answer holds only columns the writer named and may read (`tables/rows-withheld-write`), so the writer can show what changed and read the row again. Where an operation before this one is refused, `details.operation` names that operation, and a row beside it would describe an operation the answer does not name, so `details.row` is left out.

**Tests:** `compliance/table-rows-expect.test.ts › refuses a patch whose expect names a value the row no longer holds, answering row_changed with the row's values now`, `› refuses a delete whose expect no longer holds, and keeps the row`, `› refuses a whole batch for one operation whose expect no longer holds, and writes none of it`, `› takes an expect of 1 as holding for a stored 1.0`, `compliance/table-rows-write-version.test.ts › carries details.row only when the first operation the server refuses is the one whose expect failed`.

### `tables/rows-expect-unnamed`

When a `patch` or a `delete` names `expect`, the server MUST NOT compare a column `expect` does not name.

**Reason:** a writer names the columns its write depends on; another writer may change the others.

**Tests:** `compliance/table-rows-expect.test.ts › compares only the columns expect names`.

### `tables/rows-expect-null`

When `expect` names `null` for a column, the server MUST take the column as holding the value `expect` names only while the row holds no value for it.

**Reason:** a row holds no `null` (`tables/rows-put-null`), so `null` is the value a writer read where the column held none.

**Tests:** `compliance/table-rows-expect.test.ts › takes null in expect as no value, and a value as not matching none`.

### `tables/rows-expect-in-order`

When a batch names one row in more than one operation, the server MUST compare each operation's `expect` with the row as the operations before it in the batch leave it.

**Tests:** `compliance/table-rows-expect.test.ts › compares expect with the row as the operations before it in the batch leave it`.

### `tables/rows-expect-delete-absent`

When a `delete` that names `expect` names a row the table does not hold, the server MUST answer its outcome `absent`.

**Reason:** the row is gone either way, and a delete overwrites no value; a delete sent again after a lost answer is acknowledged as `tables/rows-delete-absent` acknowledges one without `expect`.

**Tests:** `compliance/table-rows-expect.test.ts › answers a patch with expect of a row deleted since it was read row_not_found, and a delete absent`.

### `tables/rows-expect-atomic`

When two batches name in `expect` the same value for a column of one row and each changes it, the server MUST apply the batch it writes first and answer the other `409 row_changed`.

**Reason:** the server compares `expect` inside the write that applies the batch, so no other write lands between the comparison and the change.

**Tests:** `compliance/table-rows-expect.test.ts › lands one of two writers that race with the same expect, and refuses the other row_changed`.

### `tables/rows-expect-unstored`

When an operation names `expect`, the server MUST NOT count it toward the length that `tables/rows-row-limit` limits.

**Reason:** `expect` is a check on the row, not a value it holds, so the row, its change log and its event hold only what `values` leaves.

**Tests:** `compliance/table-rows-expect.test.ts › does not count expect toward the size of the row`.

### `tables/rows-expect-put-refused`

If a `put` names `expect`, then the server MUST answer `400 validation_error` naming `operations.<index>.expect`.

**Reason:** a `put` creates the row when the table does not hold it, so it may have no row to compare with. A `patch` that names every column, with `null` for each to clear, writes the row a `put` writes and can name `expect`.

**Tests:** `compliance/table-rows-expect.test.ts › refuses expect on a put, naming it`.

### `tables/rows-expect-refused`

If an operation's `expect` is not an object, then the server MUST answer `400 validation_error` naming `operations.<index>.expect`.

**Tests:** `compliance/table-rows-expect.test.ts › refuses an expect that is not an object, naming it`.

### `tables/rows-expect-unknown-column`

If an operation's `expect` names a column the table does not declare, then the server MUST answer `400 validation_error` naming `operations.<index>.expect.<column>`.

**Tests:** `compliance/table-rows-expect.test.ts › refuses an expect naming a column the table does not declare, naming the column`.

### `tables/rows-in-order`

When a batch names one row in more than one operation, the server MUST apply each operation to the row as the operations before it in the batch leave it.

**Tests:** `compliance/table-rows.test.ts › applies operations on one row in the order they are sent`.

### `tables/rows-all-or-none`

If the server refuses a batch, or any operation of it, then the server MUST write none of the batch.

**Tests:** `compliance/table-rows.test.ts › refuses a patch of a row the table does not hold, and writes nothing of its batch`, `compliance/table-rows-version.test.ts › refuses a delete naming a version the row has left, naming each such row, and writes none of the batch`, `compliance/table-rows-expect.test.ts › refuses a whole batch for one operation whose expect no longer holds, and writes none of it`, `compliance/table-rows.test.ts › writes nothing of a batch with one bad operation among many`, `› refuses a patch that would leave a row over 64 KiB`, `› reads rows as the item is read, and refuses a key with read but not write`, `› refuses to read or write the rows of an item in the bin`, `› refuses a put or patch naming a column whose value the key may not read, and writes nothing of its batch`.

### `tables/rows-operations-required`

If a batch has no `operations`, or `operations` is not a list of objects or is empty, then the server MUST answer `400 validation_error` naming `operations`.

**Tests:** `compliance/table-rows.test.ts › refuses a batch with no operations`.

### `tables/rows-unknown-column`

If an operation's `values` names a column the table does not declare, then the server MUST answer `400 validation_error` naming `operations.<index>.values.<column>`.

**Tests:** `compliance/table-rows.test.ts › refuses a value of the wrong kind, a missing required column and an unknown column, naming each`.

### `tables/rows-value-rules`

If a value breaks a rule its column states, in its `type`, `enum_values`, `format`, `max_length`, `minimum` or `maximum`, then the server MUST answer `400 validation_error` naming `operations.<index>.values.<column>`.

**Reason:** a column holds the values a field of its type holds.

**Tests:** `compliance/table-rows.test.ts › refuses a value of the wrong kind, a missing required column and an unknown column, naming each`.

### `tables/rows-number-exact`

If an operation of `POST /items/{id}/tables/{table}/rows` names in its `values` or its `expect`, at any depth, a whole number written with digits other than the shortest decimal that reads back as the same IEEE 754 double (`items/property-number-kept`), then the server MUST answer `400 validation_error` with `details.operation` naming the operation and `details.errors` naming the first such value in `path`, as `/operations/<index>/values/<column>` or `/operations/<index>/expect/<column>` and the path inside the value, and no other, with the message `items/property-number-exact` gives.

**Reason:** a row holds a number as the double a JSON client holds, so `1152921504606846976` would be stored and served back as `1152921504606847000` with nothing said. A column that takes text takes the digits as a string, and an integer column holds only whole numbers up to 2^53 - 1. The batch is refused whole (`tables/rows-all-or-none`).

**Tests:** `compliance/table-rows.test.ts › refuses %s in a put, a patch and a nested value, naming the operation and the value, and writes none of the batch`, `› refuses a whole number of 400 digits, which no float holds, naming the value`, `compliance/table-rows-expect.test.ts › refuses a whole number in expect that a float does not keep, naming the value`, `compliance/table-rows-mcp.test.ts › refuses a whole number in expect that a float does not keep, as the write door does`.

### `tables/rows-number-kept`

When a row write names a whole number written with the shortest decimal that reads back as the same IEEE 754 double, the server MUST store the double it names and serve it in those digits, and a string in a text column in the digits sent.

**Tests:** `compliance/table-rows.test.ts › keeps a whole number a float holds, and serves it in the digits it is served as, where a string keeps the digits sent`.

### `tables/rows-required`

If a `put` leaves out a column the table declares `required` that `tables/rows-withheld-put-kept` does not keep, or a `patch` sends `null` for one, then the server MUST answer `400 validation_error` naming `operations.<index>.values.<column>`.

**Tests:** `compliance/table-rows.test.ts › refuses a value of the wrong kind, a missing required column and an unknown column, naming each`, `› keeps a value the key may not read in each column a put leaves out`.

### `tables/rows-item-missing`

If a value in a column of type `item` is not the id of an item the writing key may read, outside the bin, and is not the id `tables/rows-item-binned-kept` accepts, then the server MUST answer `400 validation_error` naming `operations.<index>.values.<column>`.

**Reason:** a row points at an item that exists when it is written, and a write never learns of an item its key cannot read.

**Tests:** `compliance/table-rows.test.ts › refuses an item column naming an item that does not exist or that the key may not read`, `› takes back the id of an item now in the bin that a column already holds, and refuses it as a new reference`.

### `tables/rows-item-binned-kept`

When a `put` or `patch` sends, for a column of type `item`, the id the row already holds in that column, and the item that id names is in the bin and of a type the writing key may read, the server MUST accept the id.

**Reason:** a key that reads a row, edits it and puts it back sends the id it read; the item's move to the bin does not make that round trip fail, and a write that names a binned item the column does not hold stays refused under `tables/rows-item-missing`.

**Tests:** `compliance/table-rows.test.ts › takes back the id of an item now in the bin that a column already holds, and refuses it as a new reference`.

### `tables/rows-item-constraint`

If a value in a column of type `item` names an item of a type the column's `type_constraints` does not admit, then the server MUST answer `400 validation_error` naming `operations.<index>.values.<column>`.

**Tests:** `compliance/table-rows.test.ts › refuses an item column naming an item of a type its constraints do not admit`.

### `tables/rows-batch-limit`

If a batch holds more than 1000 operations, then the server MUST answer `400 validation_error` naming `operations`.

**Reason:** a batch of 1000 rows of 1 KB each holds the writer for about 10 ms on the server's reference machine, so no other write waits long behind it.

**Tests:** `compliance/table-rows.test.ts › refuses a row over 64 KiB and a batch over 1000 operations`.

### `tables/rows-row-limit`

If the values of the row an operation would leave, written as JSON, are longer than 65536 bytes (64 KiB), then the server MUST answer `400 validation_error` naming `operations.<index>.values`.

**Reason:** a row is small; a long text belongs in a file item the row points at. A `patch` adds to what the row holds, so the limit holds for the row it leaves, not for what it sends.

**Tests:** `compliance/table-rows.test.ts › refuses a row over 64 KiB and a batch over 1000 operations`, `› refuses a patch that would leave a row over 64 KiB`.

### `tables/rows-row-limit-message`

If the server refuses an operation under `tables/rows-row-limit`, then the server MUST say in the refusal's message that a long text is kept in a file item that the row names in an item column.

**Reason:** a person or an agent that meets the limit with a long text needs the way past it, which is a file the row points at.

**Tests:** `compliance/table-rows.test.ts › refuses a row over 64 KiB and a batch over 1000 operations`, `› refuses a patch that would leave a row over 64 KiB`.

### `tables/rows-batch-answer`

When a batch changes at least one row, the server MUST answer the batch's UUIDv7 in `batch`.

**Tests:** `compliance/table-rows.test.ts › takes a put sent twice as one row, the second unchanged`.

### `tables/rows-batch-none`

When a batch changes no row, the server MUST answer `batch` `null`.

**Tests:** `compliance/table-rows.test.ts › takes a put sent twice as one row, the second unchanged`, `› acknowledges a delete of a row the table does not hold`.

### `tables/rows-batch-time`

When a batch changes at least one row, the server MUST answer the batch's time in `last_activity_at`.

**Reason:** the batch's time is each changed row's `updated_at` and the `last_activity_at` of the `rows.changed` event (`tables/rows-event`). An item that held a later `last_activity_at` keeps it (`tables/last-activity`), so the answer can be earlier than the item's own.

**Tests:** `compliance/table-rows-lifecycle.test.ts › answers the batch's time as last_activity_at, and the item's own where the batch changes no row`.

### `tables/rows-batch-none-time`

When a batch changes no row, the server MUST answer the item's `last_activity_at` in `last_activity_at`.

**Tests:** `compliance/table-rows-lifecycle.test.ts › answers the batch's time as last_activity_at, and the item's own where the batch changes no row`.

### `tables/rows-keyed`

The server MUST honor an `Idempotency-Key` on `POST /items/{id}/tables/{table}/rows` and `POST /items/{id}/tables/{table}/batches/{batch}/undo`, as `items/idempotency-replay` says.

**Reason:** a device sends a batch again after an answer it lost (`queue-and-verdicts/rows-joined-again`), and a `patch` or an undo run twice would overwrite a change made between the two or undo the undo.

**Tests:** `compliance/table-rows-keyed.test.ts › answers a batch sent again under its key from the record, keeping a change made between the two`, `› answers an undo sent again under its key from the record, undoing once`.

### `tables/rows-keyed-reauthorized`

When a credential repeats a batch or an undo under its `Idempotency-Key` and may no longer write the item's type, the server MUST answer `403 type_not_permitted`.

**Reason:** a kept answer is replayed only to a credential that could make the write now (`items/replay-reauthorized`).

**Tests:** `compliance/table-rows-keyed.test.ts › answers a batch sent again under its key from the record, keeping a change made between the two`.

### `tables/rows-keyed-once`

When a credential repeats under its `Idempotency-Key` a batch holding a `put`, a `patch` or a `delete`, including a batch whose first answer the credential never read, the server MUST NOT change a row, log a batch or announce an event again.

**Reason:** a `patch` or a `delete` sent again after a lost answer cannot be told from a new one without the key, and a `delete` run twice answers `absent` for a row it deleted the first time. The answer is the first answer's (`items/idempotency-replay`).

**Tests:** `compliance/table-rows-keyed.test.ts › answers a put, a patch and a delete sent again under their key from the record, writing each once`, `› answers a delete by version sent again under its key as the first send was answered, whatever the row's version is since`, `› writes a batch once when its answer was lost and the batch is sent again`.

### `tables/rows-keyed-reused`

If a credential sends a batch under an `Idempotency-Key` it used with another batch, then the server MUST answer `422 idempotency_key_reused`.

**Reason:** `items/idempotency-reused` states the refusal for every keyed door, and a batch is a body whose operations change rows.

**Tests:** `compliance/table-rows-keyed.test.ts › refuses a key sent again with another batch, writing nothing`.

### `tables/rows-keyed-reused-writes-nothing`

If the server answers `422 idempotency_key_reused` to a batch, then the server MUST NOT change a row.

**Tests:** `compliance/table-rows-keyed.test.ts › refuses a key sent again with another batch, writing nothing`.

### `tables/table-not-found`

If a door under `/items/{id}/tables/{table}` names a table that the item's type does not declare and the item does not keep under `tables/own-table-listed`, and the key may read the item, then the server MUST answer `404 table_not_found`.

**Tests:** `compliance/table-rows.test.ts › answers table_not_found for a table the type does not declare`, `compliance/table-rows-own.test.ts › answers table_not_found for a table other than the one the item keeps`, `compliance/table-rows-undo.test.ts › answers table_not_found for an undo once a forced change removed the table`.

### `tables/table-not-found-hidden`

If a key may not read an item, then the server MUST answer each door under `/items/{id}/tables` `404 item_not_found`, and not `404 table_not_found`, for a table the item's type does not declare.

**Reason:** `table_not_found` says that the item exists and what its type declares, which a key that may not read the item must not learn. `tables/rows-read-access` states the answer for a table the type declares.

**Tests:** `compliance/table-rows.test.ts › answers item_not_found, and not table_not_found, to a key that may not read the item`.

## Row versions

### `tables/row-version`

When a write changes a row, the server MUST give the row a `version`, a whole number of at most 2^53 - 1, greater than every `version` it has given a row.

**Reason:** a reader that holds a version knows whether the row is still in the state it read. A row deleted and put again under its ID takes a greater version, so no two states of a row share one. A write is any batch or undo, and a batch may give the rows it changes one version.

**Tests:** `compliance/table-rows-version.test.ts › raises a row's version on each write that changes it, an undo included`, `› gives a row deleted and put again under its id a greater version`.

### `tables/row-version-time`

When a write changes a row, the server MUST give the row a `version` of at least the time of the write in milliseconds since 1970-01-01T00:00:00Z.

**Reason:** a server restored from a backup holds no record of the versions it gave after the backup, and the time keeps it from giving one of them again.

**Tests:** `compliance/table-rows-version.test.ts › raises a row's version on each write that changes it, an undo included`.

### `tables/row-version-unchanged`

When a write leaves a row as it is, the server MUST keep the row's `version`.

**Tests:** `compliance/table-rows-version.test.ts › keeps a row's version through a write that leaves it as it is`.

### `tables/row-version-read`

The server MUST answer each row's `version` wherever it answers the row on a read, with or without `columns`.

**Tests:** `compliance/table-rows-version.test.ts › answers a row's version on a read and a page, with or without columns, and in a batch's results`.

### `tables/row-version-answered`

When a batch applies a `put` or a `patch`, the server MUST answer in the operation's result the `version` the operation left the row at.

**Reason:** a writer that deletes the row later names the version it wrote without reading the row again.

**Tests:** `compliance/table-rows-version.test.ts › answers a row's version on a read and a page, with or without columns, and in a batch's results`.

### `tables/row-version-previous`

When a batch applies a `put` or a `patch` to a row the table held before the batch, the server MUST answer in the operation's result, as `previous_version`, the `version` the row had before the batch.

**Reason:** a writer that changed columns of a row it had read learns whether another write came between.

**Tests:** `compliance/table-rows-version.test.ts › answers a row's version on a read and a page, with or without columns, and in a batch's results`.

### `tables/row-fingerprint`

When the server answers a row's `version` to a credential that `versions/fingerprint-disclosure` lets it answer the row's fingerprint to, the server MUST answer the row's `fingerprint` beside it.

**Reason:** a row's version is given from the time and the versions the server holds (`tables/row-version-time`), and neither survives a restore or a clock set back with certainty, so a reader tells the values it read from other values under the same number by the fingerprint. This covers a read, a page, a batch's results, a replayed answer and an event.

**Tests:** `compliance/version-fingerprints.test.ts › answers a row's fingerprint, the digest of every value it holds, on a batch, a read and a page, whatever columns a read names`, `› replays a row batch under its Idempotency-Key with the fingerprints the first answer carried`, `› carries the fingerprint on an item, an edge and a rows event, and null for a row the stream's key may not read whole`.

### `tables/row-fingerprint-values`

The server MUST answer as a row's `fingerprint` the fingerprint, computed as `versions/fingerprint-bytes` states with the kind `row`, of the object of every value the row holds in `values`, whatever `columns` the read names.

**Reason:** `refs` is derived from the values, and the `columns` a read names chooses what is answered, not what the row holds.

**Tests:** `compliance/version-fingerprints.test.ts › answers a row's fingerprint, the digest of every value it holds, on a batch, a read and a page, whatever columns a read names`.

### `tables/row-fingerprint-withheld`

When the server answers a row that holds a value it would withhold from the credential on a read of the whole row, the server MUST answer the row's `fingerprint` as `null`, whatever `columns` the read names.

**Reason:** a fingerprint of values that include one the key may not read would let the key test a guess at that value. The server judges the row's whole values, not the `withheld` list of the answer, which names only the columns the read asked for, and a batch's results carry no such list. This holds for the row a `put` leaves holding a value it kept for the key (`tables/rows-withheld-put-kept`).

**Tests:** `compliance/version-fingerprints.test.ts › answers a null fingerprint for a row holding a value the key may not read, whatever columns it names, in a read, a page and a batch`.

### `tables/row-previous-fingerprint`

When a batch answers `previous_version` for an operation, the server MUST answer beside it, as `previous_fingerprint`, the fingerprint the row had before the batch, or `null` where the row then held a value it would withhold from the writing key.

**Reason:** the fingerprint of the row before the batch and that of the row after it are two states, and each is answered only where the key may read it all (`versions/fingerprint-disclosure`). A writer learns from the pair whether the row it changed held what it read.

**Tests:** `compliance/version-fingerprints.test.ts › answers a row's fingerprint, the digest of every value it holds, on a batch, a read and a page, whatever columns a read names`, `› answers a null fingerprint for a row holding a value the key may not read, whatever columns it names, in a read, a page and a batch`.

## Writing a row by its version

A `put`, a `patch` or a `delete` may name in `version` the version of the row its writer read, and in `fingerprint` the fingerprint it read with it, so the write changes only the state the writer saw. A `put` names `version: 0` for a row its writer read as absent.

### `tables/rows-write-version`

When each `put` or `patch` that names a `version` names the version its row had before the batch, or `0` for a `put` of a row the table did not hold, and the row's fingerprint where it names a `fingerprint`, the server MUST apply the batch as it applies one whose operations name no `version`.

**Tests:** `compliance/table-rows-write-version.test.ts › applies a put and a patch naming the version their row had before the batch, version 0 for an absent row, and the row's fingerprint`.

### `tables/rows-write-version-changed`

If a `put` or a `patch` names a `version` other than the one its row had before the batch, or a `fingerprint` other than the row's, and `tables/rows-write-version-same` does not exempt it, then the server MUST answer `409 row_changed`, naming the operation in `details.rows` as `tables/rows-changed-rows` gives.

**Reason:** another write changed the row after the writer read it, or a restore gave its version to other values, and the write would replace what the writer never saw.

**Tests:** `compliance/table-rows-write-version.test.ts › refuses a put or a patch naming another version or fingerprint row_changed, and writes nothing of the batch`, `› names each refused operation in details.rows with its index, its row's id, and the version and fingerprint the row held before the batch, null for a row the table did not hold, an expect refusal included`.

### `tables/rows-write-version-absent`

If a `put` names a `version` of 1 or more for a row the table did not hold before the batch, then the server MUST answer `409 row_changed`, naming the operation in `details.rows` as `tables/rows-changed-rows` gives.

**Reason:** a delete of a row that is gone is answered `absent` (`tables/rows-delete-version-absent`), since the row is as its writer wanted, but a put would bring back a row another writer removed after the writer read it. A patch of a row the table does not hold is refused whatever it names.

**Tests:** `compliance/table-rows-write-version.test.ts › refuses a put naming a version of 1 or more for a row the table did not hold, and one naming version 0 for a row it held`, `› names each refused operation in details.rows with its index, its row's id, and the version and fingerprint the row held before the batch, null for a row the table did not hold, an expect refusal included`.

### `tables/rows-write-version-zero`

If a `put` names `version: 0` for a row the table held before the batch, and `tables/rows-write-version-same` does not exempt it, then the server MUST answer `409 row_changed`, naming the operation in `details.rows` as `tables/rows-changed-rows` gives.

**Reason:** the writer read the row as absent, so a row there now was put by another writer, whose values the put would replace.

**Tests:** `compliance/table-rows-write-version.test.ts › refuses a put naming a version of 1 or more for a row the table did not hold, and one naming version 0 for a row it held`, `› names each refused operation in details.rows with its index, its row's id, and the version and fingerprint the row held before the batch, null for a row the table did not hold, an expect refusal included`.

### `tables/rows-write-version-same`

When a `put` or a `patch` names a `version` or a `fingerprint` other than its row's, `version: 0` included, and would leave the row, as the operations before it in the batch leave it, holding the values it holds, the server MUST NOT refuse the operation for its `version` or `fingerprint`.

**Reason:** a writer that sends a write again after a lost answer, once the record of its `Idempotency-Key` is gone, names the version it read before its first send landed. The row holds what the writer asked for, so nothing another writer made is replaced, and a refusal would keep blocked a write that already landed. The operation then leaves the row as it is and is answered `unchanged` (`tables/rows-put-repeat`, `tables/rows-patch-same`). The exemption waives the version and the fingerprint alone (`tables/rows-write-version-same-only`).

**Tests:** `compliance/table-rows-write-version.test.ts › takes a put or a patch naming a stale version or fingerprint that leaves the row as the batch found it, answered unchanged`.

### `tables/rows-write-version-same-only`

If an operation that `tables/rows-write-version-same` exempts, or another operation of its batch, would be refused for its authorization, its input, its `expect` (`tables/rows-expect-changed`) or `tables/rows-fingerprint-withheld`, then the server MUST refuse the batch as it would if the operation named no `version` or `fingerprint`.

**Reason:** an unchanged value says only that the operation's own change has landed, not that a condition the writer set on another column holds, so a patch that sets `x` to the value it holds and names `expect: {"y": 1}` is refused when `y` holds 2. A fingerprint named for a row holding a value withheld from the key is refused whatever the row holds, so the answer never turns on the withheld value.

**Tests:** `compliance/table-rows-write-version.test.ts › still refuses an exempt operation for its expect or its input, or for a fingerprint named for a row the key may not read whole`.

### `tables/rows-write-version-before`

The server MUST compare the `version` and `fingerprint` a `put` or a `patch` names with the row as it stood before the batch, in the write that applies the batch.

**Reason:** as for a delete (`tables/rows-delete-version-before`, `tables/rows-delete-version-atomic`), a version names a state its writer read, and no other write lands between the comparison and the write.

**Tests:** `compliance/table-rows-write-version.test.ts › judges each named version against the row before the batch, not a state an earlier operation made`.

### `tables/rows-delete-version`

When each `delete` that names a `version` names the version its row had before the batch, the server MUST apply the batch as it applies one whose deletes name no `version`.

**Tests:** `compliance/table-rows-version.test.ts › applies a delete that names the row's version, and one that names none whatever the version`.

### `tables/rows-delete-version-changed`

If a `delete` names a `version` and the row the table held before the batch has another, then the server MUST answer `409 row_changed` with `details.operation` naming the first such operation and `details.rows` holding, for each such operation, its `operation`, the row's `id`, its `version` before the batch and, as `fingerprint`, its fingerprint then, `null` where `versions/fingerprint-disclosure` withholds it.

**Reason:** another write changed the row after the writer read it, and the delete would remove what it never saw. The server writes none of the batch (`tables/rows-all-or-none`), and names every such row at once, so a writer settles them all before it sends again.

**Tests:** `compliance/table-rows-version.test.ts › refuses a delete naming a version the row has left, naming each such row, and writes none of the batch`.

### `tables/rows-delete-version-before`

The server MUST compare the `version` a `delete` names with the row as it stood before the batch, whatever the operations before it in the batch do to the row.

**Reason:** a version names a state its writer read, and no writer can name one its own batch is about to make, so a patch and then a delete of a row a person read land together.

**Tests:** `compliance/table-rows-version.test.ts › compares a delete's version with the row as it stood before the batch`.

### `tables/rows-delete-version-absent`

When a `delete` that names a `version` names a row the table does not hold, the server MUST answer its outcome `absent`.

**Reason:** the row is gone, so the delete removes nothing newer than its writer saw, and a delete sent again after a lost answer is acknowledged. A row put again under the ID has another version (`tables/row-version`), which the delete is refused for.

**Tests:** `compliance/table-rows-version.test.ts › answers a delete with a version of a row the table does not hold absent`.

### `tables/rows-delete-version-atomic`

The server MUST compare the `version` a `delete` names in the write that applies the batch.

**Reason:** no other write lands between the comparison and the delete.

**Tests:** `compliance/table-rows-version.test.ts › lands only one of a patch and a delete that race on one version without losing the patch`.

### `tables/rows-delete-fingerprint`

If a `delete` names the `version` and a `fingerprint` other than the one its row had before the batch, then the server MUST answer `409 row_changed`, as `tables/rows-delete-version-changed` answers another version, naming the operation in `details.rows` as `tables/rows-changed-rows` gives.

**Reason:** after a restore the row can hold other values under the version the writer read, and the delete would remove what it never saw.

**Tests:** `compliance/table-rows-write-version.test.ts › refuses a delete naming its row's version and another fingerprint row_changed, and removes the row that names its own`, `› names each refused operation in details.rows with its index, its row's id, and the version and fingerprint the row held before the batch, null for a row the table did not hold, an expect refusal included`.

### `tables/rows-fingerprint-alone`

If an operation names a `fingerprint` without a `version`, beside `version: 0`, or in a form other than `versions/fingerprint-form` gives, then the server MUST answer `400 validation_error` naming `operations.<index>.fingerprint`.

**Reason:** a fingerprint is the content of the version beside it, and an absent row has none.

**Tests:** `compliance/table-rows-write-version.test.ts › refuses a fingerprint named alone, beside version 0 or out of its form, naming operations.N.fingerprint`.

### `tables/rows-fingerprint-withheld`

If a `put`, a `patch` or a `delete` names a `fingerprint` for a row holding a value the server would withhold from the writing key on a read of the row, then the server MUST answer `409 row_changed`, naming the operation in `details.rows` as `tables/rows-changed-rows` gives, whatever the fingerprint named.

**Reason:** the key is answered no fingerprint for the row (`tables/row-fingerprint-withheld`), and an answer that turned on the fingerprint would tell it whether its guess at the withheld value was right. A `row_changed` keeps a device's write for the person, where a `403` naming no grant would discard it as refused (`queue-and-verdicts/grant-malformed-refused`). Such a writer names the row's `version` with no fingerprint, and the values it can read in a patch's `expect`.

**Tests:** `compliance/table-rows-write-version.test.ts › refuses an operation naming a fingerprint for a row holding a value the key may not read row_changed whatever it names, and judges one naming the version alone`, `› still refuses an exempt operation for its expect or its input, or for a fingerprint named for a row the key may not read whole`.

### `tables/rows-changed-rows`

When the server answers `409 row_changed`, the server MUST carry in `details.rows`, for each operation it refuses for its `version` or `fingerprint` and for the operation `tables/rows-expect-changed` refuses, the operation's index in `operation`, the row's `id`, and the row's `version` and `fingerprint` as they stood before the batch, each `null` where the table did not hold the row.

**Reason:** a writer that sends the write again on what the server holds names this pair as its new base, and every refusal of a row's precondition gives it, an `expect` that failed included. A refusal under `tables/rows-expect-changed` also carries `details.row`, whose `values` are those the operations before it in the batch left in the row. The two can differ, and only the pair is a state the server held.

**Tests:** `compliance/table-rows-write-version.test.ts › names each refused operation in details.rows with its index, its row's id, and the version and fingerprint the row held before the batch, null for a row the table did not hold, an expect refusal included`, `› names every refused operation in one pass and in order, the first in details.operation: a delete naming its row's version with another fingerprint and a stale delete, a stale patch and a stale delete, and two stale patches`.

### `tables/rows-changed-withheld`

When `details.rows` names a row that held, before the batch, a value the server would withhold from the writing key on a read of the row, the server MUST answer that row's `fingerprint` in it as `null`, whether or not the operation named a `fingerprint`.

**Reason:** a fingerprint discloses every value it is a digest of (`versions/fingerprint-disclosure`), and a writer that names only a version, or only `expect`, may read no more of the row than one that names a fingerprint. It sends again with the `version` alone.

**Tests:** `compliance/table-rows-write-version.test.ts › answers a null fingerprint in details.rows for a row holding a value the key may not read, whether the operation named a fingerprint, a version alone or an expect, and replays the refusal as first answered`.

### `tables/rows-changed-first`

If a batch holds an operation refused as `row_changed` and, after it, an operation the server refuses for another reason, then the server MUST answer `409 row_changed`, naming in `details.rows` each operation refused as `row_changed` before the other refusal.

**Reason:** the server judges the operations in order and the first refusal decides the answer, so a writer reads the rows again before it hears of an operation after them. The server names each stale operation before the first refusal of another kind, since a refused operation leaves its row as the batch found it and the operations after it can still be judged. An operation refused for another reason before any stale one decides the answer, as a refusal of that kind does for a batch with no stale operation.

**Tests:** `compliance/table-rows-write-version.test.ts › answers the first refusal in order: a stale delete before an invalid operation is row_changed naming the stale delete, and an invalid operation before it is its own validation_error`.

### `tables/rows-expect-replay`

When the server replays under the same `Idempotency-Key` a `409 row_changed` that carries `details.row`, to a credential that may no longer read an item a column `expect` named holds, the server MUST answer `details.row.values` as `null`.

**Reason:** the values answered are those of the columns `expect` named, which the key could read when the answer was made (`tables/rows-withheld-write`), and a replay is authorized afresh (`items/replay-reauthorized`) as the values of an undo are (`tables/undo-answer-rows`).

**Tests:** `compliance/table-rows-expect.test.ts › replays a refused expect with null values for a key that may no longer read an item a column it named holds`.

### `tables/rows-delete-version-refused`

If an operation's `version` is not a whole number from 1 to 2^53 - 1, and is not `0` in a `put`, then the server MUST answer `400 validation_error` naming `operations.<index>.version`.

**Tests:** `compliance/table-rows-version.test.ts › refuses a version that is not a whole number from 1, naming it`.

## Who may read and write rows

### `tables/rows-read-access`

If a key may not read an item, by its type or because no item holds the id, then the server MUST answer each door under `/items/{id}/tables` `404 item_not_found`.

**Reason:** reading a table is reading its item.

**Tests:** `compliance/table-rows.test.ts › reads rows as the item is read, and refuses a key with read but not write`.

### `tables/rows-write-access`

If a key that may read an item's type and not write it sends `POST /items/{id}/tables/{table}/rows`, then the server MUST answer `403 type_not_permitted`.

**Tests:** `compliance/table-rows.test.ts › reads rows as the item is read, and refuses a key with read but not write`.

### `tables/rows-bin-read`

When a read under `/items/{id}/tables` names an item in the bin whose type the key may read, the server MUST answer `404 item_not_found` with `details` of exactly `{ "trashed": true }`.

**Reason:** an item in the bin reads as `errors/bin-read` says, and its rows with it.

**Tests:** `compliance/table-rows.test.ts › refuses to read or write the rows of an item in the bin`.

### `tables/rows-bin-write`

When `POST /items/{id}/tables/{table}/rows` names an item in the bin whose type the key may read, the server MUST answer `404 item_not_found` with `details` of exactly `{ "trashed": true }`.

**Tests:** `compliance/table-rows.test.ts › refuses to read or write the rows of an item in the bin`.

### `tables/rows-item-withheld`

When a row holds in a column of type `item` the id of an item the reading key may not read, the server MUST answer the row without the column in `values` and with the column named in `withheld`.

**Reason:** the row is the reader's to see, and the item it names is not.

**Tests:** `compliance/table-rows.test.ts › withholds an item column's id from a key that may not read the item, and keeps the row`.

### `tables/rows-item-origin`

While a row holds a value that was written to a column of type `item`, the server MUST withhold it as the id of an item under `tables/rows-item-withheld` and `tables/rows-event-withheld`, whatever the item's type declares for the column since.

**Reason:** a forced change that removes the column or changes its `type`, or a retype of the item, keeps the value, and never shows it to a key that may not read the item it names.

**Tests:** `compliance/table-rows-lifecycle.test.ts › withholds an item id a row holds after its column is removed or retyped, or its item is retyped`, `compliance/table-rows-events.test.ts › withholds an item id a row holds from a stream after its column is removed`.

### `tables/rows-item-gone`

While a row holds a value that was written to a column of type `item` as the id of an item no longer held, the server MUST withhold it under `tables/rows-item-withheld` and `tables/rows-event-withheld` only from a key that may not read every type, a key that may read every type being one whose `type_permissions` grant read on `*` and narrow no type below it.

**Reason:** a purge leaves the id in the rows that name the item, and only a key that may read every type could have read whatever item it named.

**Tests:** `compliance/table-rows-lifecycle.test.ts › shows the id of a purged item to a key that reads every type, and withholds it from any other`, `› shows a purged item's id to a key that reads every type after its column is removed or retyped, and withholds it from any other`, `compliance/table-rows-events.test.ts › sends a purged item's id to a stream that reads every type, and withholds it from any other`.

### `tables/rows-item-unwritten`

While a row holds in a column of type `item` a text value that was not written to a column of type `item`, the server MUST withhold it under `tables/rows-item-withheld`, `tables/rows-event-withheld` and `tables/rows-withheld-reads` from a key that may not read every type.

**Reason:** a forced change from `string` to `item` leaves text the server holds no item for, and that text says nothing of whether it names an item or what type that item has. A number names no item, so the server shows it. A key that reads every type could have read whatever the value names.

**Tests:** `compliance/table-rows-lifecycle.test.ts › withholds an item id written while the column was a string from a key that may not read the item, before and after the server records it, and shows it to a key that reads every type`, `compliance/table-rows-lifecycle.test.ts › records the ids of a large table a page at a time in table-row-cleanup, withholding them from a key that may not read the item meanwhile`, `compliance/table-rows-events.test.ts › withholds a value left in a column forced from string to item from a stream that may not read every type`.

### `tables/rows-item-recorded`

When `table-row-cleanup` has run after a row holds in a column of type `item` a text value that was not written to a column of type `item`, the server MUST treat each such value that is the id of an item the server holds as written to a column of type `item`, as `tables/rows-item-origin` states.

**Reason:** a forced change from `string` to `item` leaves such values, and so does a restore that puts back a value no reference was kept for. A key that may read the item such a value names then reads the value, a key that may not still does not, and a grouping keys the row by the id. A value that is not the id of an item the server holds stays under `tables/rows-item-unwritten`.

**Tests:** `compliance/table-rows-lifecycle.test.ts › withholds an item id written while the column was a string from a key that may not read the item, before and after the server records it, and shows it to a key that reads every type`, `compliance/table-rows-lifecycle.test.ts › records the ids of a large table a page at a time in table-row-cleanup, withholding them from a key that may not read the item meanwhile`.

### `tables/rows-item-undo-recorded`

When an undo puts back in a column of type `item` a text value that is the id of an item the server holds and that the change log kept no reference for, the server MUST treat the value as written to a column of type `item` in the write of the undo, as `tables/rows-item-origin` states.

**Reason:** an undo writes only the rows of one batch, so it records them itself, and a write that leaves such a value alone leaves `table-row-cleanup` nothing to walk the table for. A value that is not the id of an item the server holds stays under `tables/rows-item-unwritten`.

**Tests:** `compliance/table-rows-lifecycle.test.ts › records the id an undo puts back into a column forced to item, so a key that reads the item sees it`.

### `tables/rows-withheld-write`

If a `put` or `patch` names in `values`, or a `patch` or `delete` names in `expect`, a column whose value the server would withhold from the writing key on a read of the row, then the server MUST answer `403 forbidden` with `details.operation` naming the operation and `details.column` naming the column.

**Reason:** a write that compared the value, or replaced it, would tell the key which item the value names or remove a reference it cannot see; the refusal tells it only what `withheld` on a read already shows.

**Tests:** `compliance/table-rows.test.ts › refuses a put or patch naming a column whose value the key may not read, and writes nothing of its batch`, `compliance/table-rows-lifecycle.test.ts › refuses a write naming an item id the key may not read after its column is retyped, whatever value it sends`, `compliance/table-rows-expect.test.ts › refuses an expect naming a column whose value the key may not read, and writes nothing of its batch`.

### `tables/rows-withheld-put-kept`

When a `put` replaces a row, the server MUST keep in the row each value it would withhold from the writing key on a read of the row.

**Reason:** a key that reads a row, edits what it sees and puts it back leaves the reference it could not see as it was.

**Tests:** `compliance/table-rows.test.ts › keeps a value the key may not read in each column a put leaves out`.

### `tables/rows-withheld-delete`

When a key that may write an item's type sends a `delete` of a row holding a value the server would withhold from the key on a read of the row, the server MUST delete the row.

**Reason:** the key may write the table; what it may not see is the item the value names, which the delete leaves alone.

**Tests:** `compliance/table-rows.test.ts › deletes a row holding a value the key may not read`.

### `tables/rows-withheld-reads`

When the server withholds a row's value from the reading key, the server MUST select, sort and total the row, and continue a page after it, as though the row held no value for the column.

**Reason:** a filter, an order, a total or a cursor that read the value would tell the key which item it names.

**Tests:** `compliance/table-rows-reads.test.ts › filters, totals and pages a withheld item id as no value, and sorts every item id as no value for every reader`.

## Reading rows

### `tables/item-tables-list`

When a caller that may read an item sends `GET /items/{id}/tables`, the server MUST answer in `data` each table the item's type declares, by name, with its `row_count`, `bytes`, `last_batch` and `changed_at`.

**Tests:** `compliance/table-rows-reads.test.ts › lists the tables an item's type declares with what each holds`.

### `tables/rows-page`

When a caller sends `GET /items/{id}/tables/{table}/rows` with no `sort` for a table that names no `order`, the server MUST answer the rows in `data` by `id` ascending, at most `limit` of them, with a `next_cursor` that continues the page while more remain.

**Tests:** `compliance/table-rows-reads.test.ts › pages a table's rows by id, continuing by a signed cursor`.

### `tables/rows-default-order`

When a caller sends `GET /items/{id}/tables/{table}/rows` with no `sort` for a table that names an `order`, the server MUST answer the rows as it would for `sort` naming `values.<order>` with the same `direction`, so `asc` unless the caller names `desc`.

**Reason:** a table names its `order` for the way its rows read, such as a conversation's messages by `sent_at`, so a row written late, by an import or a retried send, takes its place and not the end of the listing. `sort` still wins, and `sort=id` reads by `id`.

**Tests:** `compliance/table-rows-reads.test.ts › reads a table's rows in its declared order when no sort is named`, `› reads a declared order descending, rows without a value last and ties by id`, `› continues a declared order across pages by its cursor, skipping none and repeating none`, `› answers a sort that is named, whatever the table's order`, `compliance/conversation.test.ts › reads the messages in sent_at order by default, however they were written`, `cli/tables.test.ts › reads a table in its declared order by default, and by id when asked`.

### `tables/rows-default-order-cursor`

If a `cursor` was answered for a listing with no `sort` and the table has since changed its `order`, removed it or changed the type of its column, then the server MUST answer `400 validation_error` naming `cursor`.

**Reason:** the position a cursor holds is a value of the column the listing was read by, and a page that continued from it by another column would skip or repeat rows.

**Tests:** `compliance/table-rows-reads.test.ts › refuses a cursor of a default listing once the table's order has changed`.

### `tables/rows-limit`

If `limit` is not a whole number from 1 to 1000, then the server MUST answer `400 validation_error` naming `limit`.

**Tests:** `compliance/table-rows-reads.test.ts › pages a table's rows by id, continuing by a signed cursor`.

### `tables/rows-limit-default`

When a caller sends `GET /items/{id}/tables/{table}/rows` with no `limit`, the server MUST answer at most 100 rows in `data`, with a `next_cursor` while more remain.

**Tests:** `compliance/table-rows-reads.test.ts › answers 100 rows when no limit is named, and the rest on the next page`.

### `tables/rows-cursor`

If a `cursor` was not answered for the same item, table, `filter`, `sort`, `direction` and, when `sort` names a column, the same `type` of that column, then the server MUST answer `400 validation_error` naming `cursor`.

**Reason:** a position read as one kind of value cannot continue a page read as another, and a page that continued from it would end the walk with rows unread. A cursor for a `sort` that names a column, answered by a server that sorted a value written as an item's ID by that ID, was answered for another order (`tables/rows-sort-item-id`), so it is refused the same way rather than repeat rows.

**Tests:** `compliance/table-rows-reads.test.ts › pages a table's rows by id, continuing by a signed cursor`, `› refuses a cursor answered for the other direction`, `› refuses a cursor answered before the sorted column changed type`.

### `tables/rows-cursor-size`

When `GET /items/{id}/tables/{table}/rows` answers a `next_cursor`, the server MUST answer a cursor of at most 512 characters, however long the sort value of the last row it answers.

**Reason:** a cursor travels in a URL and in a tool call, and a text column holds up to 64 KiB.

**Tests:** `compliance/table-rows-reads.test.ts › keeps a cursor short however long the sort value is, and follows the row it names`.

### `tables/rows-cursor-continues`

When a caller continues a listing by a `cursor` that follows a row whose sort value is unchanged, the server MUST answer the rows that come after that row in the listing's order, skipping none and repeating none, whatever the length of that sort value.

**Tests:** `compliance/table-rows-reads.test.ts › keeps a cursor short however long the sort value is, and follows the row it names`, `› pages rows that share a long sort value without skipping or repeating one`.

### `tables/rows-cursor-moved`

If a `cursor` follows a row whose sort value is a text of more than 128 bytes in UTF-8, and that row has been removed or holds another sort value since the cursor was answered, then the server MUST answer `400 validation_error` naming `cursor`.

**Reason:** a cursor keeps a long sort value as a tag of it, so the page boundary is checked against the row as it is now, and a boundary that moved is refused rather than guessed.

**Tests:** `compliance/table-rows-reads.test.ts › keeps a cursor short however long the sort value is, and follows the row it names`.

### `tables/rows-filter`

When `GET /items/{id}/tables/{table}/rows` or `GET /items/{id}/tables/{table}/totals` names a `filter`, the server MUST select the rows it selects under the grammar of `search-and-filters/filter-one-grammar`, reading `values.<column>` as a column and `id` and `updated_at` as the row's own, and bounding a value by a number only on a number as `search-and-filters/filter-range-numbers` says.

**Reason:** a client that filters items filters rows with the same expressions.

**Tests:** `compliance/table-rows-reads.test.ts › filters rows on columns with the item filter grammar`, `› totals only the values of a column's own type after a forced change left others`.

### `tables/rows-filter-refused`

If a row `filter` names a column the table does not declare, or a field other than `values.<column>`, `id` and `updated_at`, then the server MUST answer `400 validation_error` naming `filter`.

**Tests:** `compliance/table-rows-reads.test.ts › filters rows on columns with the item filter grammar`.

### `tables/rows-filter-relative`

If a row `filter` holds a relative date (`search-and-filters/relative-form`), one written in another form after its word, such as `today-07`, or one in quotes where `search-and-filters/relative-quoted` refuses it, then the server MUST answer `400 validation_error` naming `filter`, with a message that says a row filter takes no such date, for rows, for totals and for totals by group.

**Reason:** only totals by group take a time zone, so a relative date would mean one day in the groups and another in the rows.

**Tests:** `compliance/table-rows-reads.test.ts › filters rows on columns with the item filter grammar`, `compliance/table-rows-groups.test.ts › refuses what the groups door does not take, naming it`.

### `tables/rows-sort`

When `GET /items/{id}/tables/{table}/rows` names `sort` as `id`, `updated_at` or `values.<column>` and `direction` as `asc` or `desc`, the server MUST answer the rows in that order, a row without the column last in either direction and a tie by `id` ascending.

**Tests:** `compliance/table-rows-reads.test.ts › sorts rows on a column, rows without it last`, `compliance/conversation.test.ts › pages the messages by sent_at in either direction, a tie by id`.

### `tables/rows-sort-text`

When a page of rows is sorted by a `string` column, the server MUST order the values by Unicode code point.

**Reason:** an app that makes fractional sort keys compares them the same way, capitals before small letters, so its keys read in the order it made them.

**Tests:** `compliance/table-own-order.test.ts › moves one row between two others by writing its sort key alone`.

### `tables/rows-sort-instant`

When a page of rows is sorted by a `datetime` column, the server MUST order the values by their instant, a calendar date as midnight UTC.

**Reason:** rows written from places with different offsets sort by when they happened, not by how the time was written.

**Tests:** `compliance/table-rows-reads.test.ts › sorts a datetime column by its instant, whatever the offset`.

### `tables/rows-sort-kind`

When a page of rows is sorted by a `datetime`, `date`, `number`, `integer` or `string` column, the server MUST sort a value of another type, and for a `date` a text that is not a calendar date, as though the row held no value for the column.

**Reason:** a type changed with `force=true` keeps the values its rows held, which may no longer be of the column's type.

**Tests:** `compliance/table-rows-reads.test.ts › sorts a value a forced change left of another type as no value`, `› sorts a date or datetime column by its own type after a forced change left other values`.

### `tables/rows-sort-item-id`

When a page of rows is sorted by `values.<column>`, the server MUST sort a value written as an item's ID as though the row held no value for the column, for every reader.

**Reason:** the server may keep the order of a table's rows by a column once for every reader, and a key that may not read the item must not learn where its ID sorts. A page sorted by a column of type `item` is therefore in `id` order, and a column changed from `item` with `force=true` keeps the IDs it held.

**Tests:** `compliance/table-rows-reads.test.ts › filters, totals and pages a withheld item id as no value, and sorts every item id as no value for every reader`, `› sorts an item id a forced change left in a column as no value, in the order column or another`.

### `tables/order-changed`

When a type's change names another column as a table's `order`, removes its `order` or changes the type of its `order` column, the server MUST answer each page of the table's rows from then on in the order `tables/rows-sort` states.

**Reason:** the server rewrites the order it keeps for a large table a page at a time, in `table-row-cleanup`, and a page read meanwhile is still sorted right.

**Tests:** `compliance/table-rows-reads.test.ts › sorts by a new order at once, while table-row-cleanup rewrites the kept order of a large table`, `› rewrites the kept order of many small tables mostly in table-row-cleanup, sorting every page right meanwhile`.

### `tables/order-change-bounded`

When a change to a type moves the order the server keeps for the rows of its items' tables, the server MUST rewrite at most 1000 rows in the write of that change and leave the rest to `table-row-cleanup`.

**Reason:** a type can have any number of items with any number of tables, and one write that rewrote them all would hold every other write.

**Tests:** `compliance/table-rows-reads.test.ts › rewrites the kept order of many small tables mostly in table-row-cleanup, sorting every page right meanwhile`.

### `tables/item-change-bounded`

When a change to a type makes a column of type `item`, the server MUST treat the values of at most 1000 rows as written to it in the write of that change under `tables/rows-item-recorded` and leave the rest to `table-row-cleanup`.

**Reason:** a type can have any number of items with any number of rows, and one write that visited them all would hold every other write. The rows left wait under `tables/rows-item-unwritten`.

**Tests:** `compliance/table-rows-lifecycle.test.ts › records the ids of a large table a page at a time in table-row-cleanup, withholding them from a key that may not read the item meanwhile`.

### `tables/sort-kept`

When a page of a table's rows is sorted by a column that is not the table's `order`, the server MUST answer each later page of the table's rows sorted by that column in the order `tables/rows-sort` states, through every write to its rows.

**Reason:** on a table with at least 20,000 rows, a requested sort can use kept keys after `table-row-cleanup` fills them. The server keeps up to 16 pairs of tables and columns across the instance. The declared `order` has its own index, and `item` columns sort by row ID. Other column sorts scan while a pair is filling or the cap prevents registration. A filter on an unindexed column can require scanning the whole table to find enough matches. A table that shrinks below 20,000 rows keeps its existing pairs.

**Tests:** `compliance/table-rows-kept-sort.test.ts › keeps large table pages in order during key fills, row writes, and column changes`.

### `tables/sort-kept-bounded`

When the server starts or stops keeping the order of a table's rows by a column, the server MUST change the order it keeps of at most 1000 rows in each write and leave the rest to `table-row-cleanup`.

**Reason:** a table can hold any number of rows, and one write that changed the order kept for all of them would hold every other write.

**Tests:** `compliance/table-rows-kept-sort.test.ts › keeps large table pages in order during key fills, row writes, and column changes`.

### `tables/columns-changed`

When a type's change removes a column from a table or changes the type of one, the server MUST answer each page of the table's rows sorted by any column from then on in the order `tables/rows-sort` states.

**Reason:** a removed or retyped column invalidates its kept keys. The server stops using those keys immediately, and `table-row-cleanup` removes them in pages. A sort by a retyped column uses its new type even before new keys are ready.

**Tests:** `compliance/table-rows-kept-sort.test.ts › keeps large table pages in order during key fills, row writes, and column changes`.

### `tables/order-undo`

When an undo puts back or removes rows of a table that names an `order`, the server MUST answer each page of the table's rows sorted by the column the table names as its `order` when the undo is made, in the order `tables/rows-sort` states.

**Reason:** an undo writes rows as any batch does, so a type's change to the `order` between a batch and its undo sorts the rows the undo puts back by the new `order`.

**Tests:** `compliance/table-rows-undo.test.ts › puts back and removes the rows of an ordered table in its order, also after its order names another column`, `compliance/table-rows-archive.test.ts › undoes a write over restored rows, putting each back as the restore wrote it`.

### `tables/order-restored`

When `POST /restore` writes the rows of a table that names an `order`, the server MUST answer each page of the table's rows sorted by that column in the order `tables/rows-sort` states from the restore's answer on.

**Reason:** the server keeps each restored row in the table's order as it writes the row, so the first read after a restore is as fast as any later one.

**Tests:** `compliance/table-rows-archive.test.ts › restores a conversation's latest messages in sent_at order straight after the restore`.

### `tables/rows-columns`

When `GET /items/{id}/tables/{table}/rows` or `GET /items/{id}/tables/{table}/rows/{row}` names `columns` as a comma-separated list of the table's columns, the server MUST answer each row with `values` holding only the named columns the row holds a value for, and `id`, `updated_at` and `version` as it answers them without `columns`.

**Reason:** a row may hold up to 64 KiB of values, and a list that shows one column of each need not carry the rest.

**Tests:** `compliance/table-rows-columns.test.ts › answers only the columns named, a row's id, updated_at and version always, and every column when none is named`, `cli/tables.test.ts › reads only the columns named with --columns, for a page and for a row, and refuses a column the table does not declare`.

### `tables/rows-columns-repeated`

When `columns` names a column more than once, the server MUST answer as though it named the column once.

**Tests:** `compliance/table-rows-columns.test.ts › takes a column named more than once as named once`.

### `tables/rows-columns-withheld`

When `columns` names a column whose value the server withholds from the reading key, the server MUST answer the column in `withheld` and not in `values`, as `tables/rows-item-withheld` states.

**Tests:** `compliance/table-rows-columns.test.ts › names a withheld column in withheld only when it is named, and never in values`.

### `tables/rows-columns-withheld-unnamed`

While `columns` does not name a column whose value the server withholds from the reading key, the server MUST NOT answer the column in `withheld`.

**Reason:** `withheld` says what a read would have shown and did not, so a column the read did not ask for is not in it.

**Tests:** `compliance/table-rows-columns.test.ts › names a withheld column in withheld only when it is named, and never in values`.

### `tables/rows-columns-selection`

When `GET /items/{id}/tables/{table}/rows` names `columns`, the server MUST select, order and page the rows as it does without `columns`, so a `filter` or a `sort` may name a column that `columns` leaves out.

**Tests:** `compliance/table-rows-columns.test.ts › selects, orders and pages the rows as without columns, a filter or sort naming a column left out`.

### `tables/rows-columns-cursor`

When a read continues a listing by a `cursor`, the server MUST take the cursor whether or not the page that answered it named `columns`, and whether or not the read that continues it does.

**Reason:** a cursor holds a position among the rows, and the columns a read shows do not move it.

**Tests:** `compliance/table-rows-columns.test.ts › continues a cursor whether or not the page that answered it or the read that continues it names columns`.

### `tables/rows-columns-refused`

If `columns` names a column the table does not declare, holds an empty entry or is empty, then the server MUST answer `400 validation_error` naming `columns`.

**Tests:** `compliance/table-rows-columns.test.ts › refuses columns that name a column the table does not declare, hold an empty entry or are empty, naming columns`.

### `tables/rows-columns-bound`

If `columns` holds more than 64 entries, then the server MUST answer `400 validation_error` naming `columns`.

**Reason:** 64 is the most columns a table declares, so a longer list repeats a column.

**Tests:** `compliance/table-rows-columns.test.ts › refuses a list of more than 64 columns and takes one of 64`.

### `tables/rows-get`

When a caller sends `GET /items/{id}/tables/{table}/rows/{row}` for a row the table holds, the server MUST answer the row.

**Tests:** `compliance/table-rows-reads.test.ts › reads one row, and answers row_not_found for a row the table does not hold`.

### `tables/row-not-found`

If `GET /items/{id}/tables/{table}/rows/{row}` names a row the table does not hold, then the server MUST answer `404 row_not_found`.

**Tests:** `compliance/table-rows-reads.test.ts › reads one row, and answers row_not_found for a row the table does not hold`.

### `tables/totals`

When a caller sends `GET /items/{id}/tables/{table}/totals`, the server MUST answer in `totals`, for each column that names `adds_up`, its total over the rows the `filter` selects, and in `row_count` how many rows it selects.

**Tests:** `compliance/table-rows-reads.test.ts › totals each column that adds up, over the rows a filter selects`.

### `tables/totals-meaning`

The server MUST answer `sum` as the sum of the column's values, `average` as their mean, `min` and `max` as the smallest and largest, a `datetime` compared and answered as its instant in UTC, and `count` as how many rows hold a value.

**Tests:** `compliance/table-rows-reads.test.ts › totals each column that adds up, over the rows a filter selects`.

### `tables/totals-own-type`

When the server answers `sum`, `average`, `min` or `max` for a column, the server MUST use only the values that the column's type takes, and never a value that a forced change left in the rows, such as a fraction in an `integer` column or a time of `24:00` in a `datetime` column.

**Reason:** text that reads as a number would otherwise add into a sum, and text that reads as a time would otherwise be the smallest of the times.

**Tests:** `compliance/table-rows-reads.test.ts › totals only the values of a column's own type after a forced change left others`, `› totals no value a forced change left that the column's type refuses`.

### `tables/totals-empty`

When no row the `filter` selects holds a value for a column that names `adds_up`, the server MUST answer its `sum` and `count` as `0`, and its `average`, `min` and `max` as `null`.

**Tests:** `compliance/table-rows-reads.test.ts › totals nothing as zero or null`.

## Totals by group

`POST /items/{id}/tables/{table}/groups` reads the rows a `filter` selects in groups: by one column named in `group`, or by two, each group of the first holding the groups of the second. A group's `key` is the value its rows hold in the column, or the first date of a `bucket`.

### `tables/groups`

When a caller sends `POST /items/{id}/tables/{table}/groups`, the server MUST answer in `groups` one group for each key that the column of the first grouping takes among the rows the `filter` selects under `tables/rows-filter`, each with its `key`, `row_count` and `totals`.

**Tests:** `compliance/table-rows-groups.test.ts › groups rows by a column, totaling each group as the totals door totals its rows`.

### `tables/groups-whole`

When the server answers `POST /items/{id}/tables/{table}/groups`, the server MUST answer `row_count` and `totals` as `GET /items/{id}/tables/{table}/totals` answers them for the same `filter`.

**Tests:** `compliance/table-rows-groups.test.ts › groups rows by a column, totaling each group as the totals door totals its rows`.

### `tables/groups-totals`

The server MUST answer each group's `row_count` and `totals` as `GET /items/{id}/tables/{table}/totals` answers them over the rows of that group alone.

**Reason:** a group's totals keep the meanings of `tables/totals-meaning`, `tables/totals-own-type` and `tables/totals-empty`, so a client reads a subtotal as it reads a total.

**Tests:** `compliance/table-rows-groups.test.ts › groups rows by a column, totaling each group as the totals door totals its rows`, `› nests the second grouping in each group of the first, with exact subtotals`.

### `tables/groups-nested`

When `group` names two groupings, the server MUST answer in each group's `groups` the groups of the second grouping among the rows of that group, each with its `key`, `row_count` and `totals`.

**Tests:** `compliance/table-rows-groups.test.ts › nests the second grouping in each group of the first, with exact subtotals`.

### `tables/groups-order`

The server MUST answer groups in ascending order of `key`, `false` before `true`, numbers by value and text by its bytes, with the group whose `key` is `null` last.

**Tests:** `compliance/table-rows-groups.test.ts › orders groups by key with the null group last`.

### `tables/groups-equal-numbers`

The server MUST count values of a `number` column that are equal as numbers, such as `1` and `1.0`, in one group.

**Tests:** `compliance/table-rows-groups.test.ts › counts equal numbers in one group and whole numbers in an integer column`.

### `tables/groups-null`

The server MUST count in the group whose `key` is `null` each row whose value in the column is missing or is not a value a write would take for the column's type, such as a text that is not a calendar date in a `date` column, a fraction or a number past 9007199254740991 either side of zero in an `integer` column, a text that is not an email address in an `email` column, or a time of `24:00` in a `datetime` column.

**Reason:** a forced change can leave values of another type in a column, and they fall in no group of the column's own type.

**Tests:** `compliance/table-rows-groups.test.ts › counts a missing value and a value of another type in the null group`, `› counts equal numbers in one group and whole numbers in an integer column`.

### `tables/groups-withheld`

When the server would withhold a row's value in a column from the reading key under `tables/rows-item-withheld`, `tables/rows-item-origin` or `tables/rows-item-gone`, the server MUST count the row in the group whose `key` is `null` for that column.

**Tests:** `compliance/table-rows-groups.test.ts › counts an item ID withheld from the key in the null group`, `› withholds an item ID left in a column forced from item to string from a key that may not read the item`, `› withholds a purged item's ID from a key that may not read every type, and keys it for one that does`.

### `tables/groups-withheld-key`

The server MUST NOT answer as a group's `key` a value it would withhold from the reading key under `tables/rows-item-withheld`, `tables/rows-item-origin` or `tables/rows-item-gone`.

**Reason:** a key would show the reader the value a row's read withholds.

**Tests:** `compliance/table-rows-groups.test.ts › counts an item ID withheld from the key in the null group`, `› withholds an item ID left in a column forced from item to string from a key that may not read the item`, `› withholds a purged item's ID from a key that may not read every type, and keys it for one that does`.

### `tables/groups-item-recorded`

When a row's value in a column of type `item` was not written to a column of type `item`, the server MUST count the row in the group whose `key` is `null` for that column.

**Reason:** the server withholds only a value it treats as an item's ID (`tables/rows-item-origin`), so a key of any other value, such as an ID a forced change from `string` left in the column until `table-row-cleanup` records it (`tables/rows-item-recorded`), could name an item the reader may not read.

**Tests:** `compliance/table-rows-groups.test.ts › counts a value with no recorded item reference in the null group after its column is forced to item`.

### `tables/groups-bucket`

When a grouping names a `bucket` of `day`, `week`, `month` or `year`, the server MUST answer as each `key` the first date of the bucket as `YYYY-MM-DD`, a week starting on a Monday.

**Tests:** `compliance/table-rows-groups.test.ts › buckets a datetime by its date in the named time zone, and in UTC when none is named`, `› buckets a date by its own date whatever the time zone`.

### `tables/groups-zone`

When a grouping names a `bucket` on a `datetime` column, the server MUST bucket each value that holds a time by its date in the `time_zone` the request names, or in UTC where it names none.

**Tests:** `compliance/table-rows-groups.test.ts › buckets a datetime by its date in the named time zone, and in UTC when none is named`.

### `tables/groups-own-date`

When a grouping names a `bucket` on a `date` column, the server MUST bucket each value by its own date, whatever the `time_zone`.

**Tests:** `compliance/table-rows-groups.test.ts › buckets a date by its own date whatever the time zone`.

### `tables/groups-instant`

When a grouping names a `datetime` column with no `bucket`, the server MUST answer the `key` of each value that holds a time as the value's instant in UTC, as `YYYY-MM-DDTHH:MM:SS.sssZ`.

**Reason:** one instant written with different offsets is one group.

**Tests:** `compliance/table-rows-groups.test.ts › buckets a datetime by its date in the named time zone, and in UTC when none is named`.

### `tables/groups-datetime-date`

When a row's value in a `datetime` column is a calendar date alone, the server MUST group the row by that date whatever the `time_zone`: with no `bucket` under the `key` of that date as `YYYY-MM-DD`, and with a `bucket` in the bucket that holds that date.

**Reason:** a date alone names no instant, so no time zone moves it to another day.

**Tests:** `compliance/table-rows-groups.test.ts › keys a calendar date in a datetime column by its own date, with or without a bucket`.

### `tables/groups-group-refused`

If `group` is not a list of one or two groupings, then the server MUST answer `400 validation_error` naming `group`.

**Tests:** `compliance/table-rows-groups.test.ts › refuses what the groups door does not take, naming it`.

### `tables/groups-by-refused`

If a grouping's `by` names a column the table does not declare, or a field other than `values.<column>`, then the server MUST answer `400 validation_error` naming `group.<index>.by`.

**Tests:** `compliance/table-rows-groups.test.ts › refuses what the groups door does not take, naming it`.

### `tables/groups-bucket-refused`

If a grouping names a `bucket` other than `day`, `week`, `month` and `year`, or a `bucket` on a column that is not of type `date` or `datetime`, then the server MUST answer `400 validation_error` naming `group.<index>.bucket`.

**Tests:** `compliance/table-rows-groups.test.ts › refuses what the groups door does not take, naming it`.

### `tables/groups-zone-refused`

If `time_zone` is not an IANA time zone name, then the server MUST answer `400 validation_error` naming `time_zone`.

**Tests:** `compliance/table-rows-groups.test.ts › refuses what the groups door does not take, naming it`.

### `tables/groups-filter-refused`

If the `filter` of `POST /items/{id}/tables/{table}/groups` is one `tables/rows-filter-refused` refuses, then the server MUST answer `400 validation_error` naming `filter`.

**Tests:** `compliance/table-rows-groups.test.ts › refuses what the groups door does not take, naming it`.

### `tables/groups-field-refused`

If the body of `POST /items/{id}/tables/{table}/groups` names a member other than `group`, `filter` and `time_zone`, then the server MUST answer `400 validation_error`.

**Tests:** `compliance/table-rows-groups.test.ts › refuses what the groups door does not take, naming it`.

### `tables/groups-read-refused`

If a caller sends `POST /items/{id}/tables/{table}/groups` for an item or a table that `GET /items/{id}/tables/{table}/totals` refuses, then the server MUST answer the code that door answers.

**Tests:** `compliance/table-rows-groups.test.ts › refuses what the groups door does not take, naming it`.

### `tables/groups-row-limit`

If the `filter` selects more than 100,000 rows, then the server MUST answer `400 validation_error` naming `filter`.

**Reason:** a read groups every row it selects at once, and a narrower filter keeps it quick.

**Tests:** `compliance/table-rows-groups.test.ts › refuses more than 100,000 rows, naming filter`.

### `tables/groups-limit`

If the rows the `filter` selects fall in more than 1,000 groups, counting the groups of both groupings, then the server MUST answer `400 validation_error` naming `group`.

**Reason:** the server answers every group whole or refuses, and never a cut answer.

**Tests:** `compliance/table-rows-groups.test.ts › refuses more than 1,000 groups across both groupings, naming group`.

### `tables/groups-keys-bound`

If the keys of the groups that the rows the `filter` selects fall in, counting the groups of both groupings, come to more than 4194304 bytes together as JSON, then the server MUST answer `400 validation_error` naming `group`.

**Reason:** a column can hold a whole text, and an answer of whole texts shows nobody how the rows group. A view's groups have the same bound (`views/groups-keys-bound`).

**Tests:** `compliance/table-rows-groups.test.ts › refuses groups whose keys come to more than 4 MiB together across both groupings, naming group, and answers what the filter narrows them to`.

### `tables/mcp-read-groups`

When `marfa_read_rows` names `group`, the server MUST answer `groups` as `POST /items/{id}/tables/{table}/groups` answers them for the same `group`, `filter` and `time_zone`.

**Tests:** `compliance/table-rows-groups-mcp.test.ts › answers groups as the groups door does, only when asked`.

### `tables/mcp-read-groups-unasked`

While a `marfa_read_rows` call names no `group`, the server MUST NOT answer `groups`.

**Tests:** `compliance/table-rows-groups-mcp.test.ts › answers groups as the groups door does, only when asked`.

### `tables/mcp-read-groups-refused`

If a `marfa_read_rows` call names a `group` or `time_zone` that `POST /items/{id}/tables/{table}/groups` refuses, then the server MUST answer a tool error with the code that door answers.

**Tests:** `compliance/table-rows-groups-mcp.test.ts › refuses groups as the groups door does`.

### `tables/mcp-read-groups-too-large`

If the answer of a `marfa_read_rows` call that names `group` would pass 40,000 characters with its `groups`, no row, the call's `cursor` as `next_cursor` and a `hint`, then the server MUST answer a tool error with a `hint` that asks for a narrower `filter` or fewer groups.

**Reason:** an agent reads every group or none, and a cut list of groups would misreport the rows.

**Tests:** `compliance/table-rows-groups-mcp.test.ts › refuses groups too large for one answer, with a hint`, `› answers no row beside groups that leave no room for one, and refuses groups that leave no room for that`.

### `tables/mcp-read-groups-no-room`

If a `marfa_read_rows` call names `group`, and the first row it selects does not fit beside the `groups` within 40,000 characters even with its text cut, then the server MUST answer no row, with the call's `cursor` as `next_cursor`, or `null` where it names none, and a `hint` to read the rows without `group`.

**Reason:** the agent has the groups, and a read without them has room for the rows.

**Tests:** `compliance/table-rows-groups-mcp.test.ts › answers no row beside groups that leave no room for one, and refuses groups that leave no room for that`.

## Rows through MCP

`marfa_read_rows` reads an item's rows and `marfa_write_rows` writes them, each for one item and one table named in `id` and `table`, with the credential's own access: the doors under the item decide, so a refusal below is the one that door answers, carried as a tool error. `marfa_get` lists an item's tables without their rows.

### `tables/mcp-read-rows`

When `marfa_read_rows` names an item and a table, the server MUST answer as `rows` the first rows `GET /items/{id}/tables/{table}/rows` answers for the same `filter`, `sort`, `direction` and `cursor`, in that door's order, and as `next_cursor` the cursor that continues after the last of them, or `null` when no row follows, except as `tables/mcp-read-groups-no-room` states.

**Reason:** an agent reads rows with the expressions and the order a client of the API uses, and a prefix of the door's page, not a different page, is what a size limit leaves.

**Tests:** `compliance/table-rows-mcp.test.ts › reads rows as the page door does, by filter, sort and cursor`, `› reads a table's order column as the page door does, in either direction`.

### `tables/mcp-read-columns`

When `marfa_read_rows` names `columns` as a list of the table's columns, the server MUST answer each row as `GET /items/{id}/tables/{table}/rows` answers it for the same `columns`.

**Reason:** an agent that reads one column of many rows keeps the answer within its budget.

**Tests:** `compliance/table-rows-mcp.test.ts › reads only the columns named, as the page door does, and keeps the budget and the cut rules`.

### `tables/mcp-read-limit`

When `marfa_read_rows` names a `limit` from 1 to 1000, the server MUST answer at most that many rows, and 50 where it names none.

**Tests:** `compliance/table-rows-mcp.test.ts › reads rows as the page door does, by filter, sort and cursor`.

### `tables/mcp-read-refused`

If a `marfa_read_rows` call names what `GET /items/{id}/tables/{table}/rows` refuses, then the server MUST answer a tool error with the code that door answers.

**Reason:** an item the credential may not read, a table the type does not declare, and a `filter`, `sort`, `direction`, `cursor`, `limit` or `columns` the door refuses are refused the same way through either door.

**Tests:** `compliance/table-rows-mcp.test.ts › refuses a read as the page door does`, `› refuses a columns list as the page door does`.

### `tables/mcp-read-totals`

When `marfa_read_rows` names `totals` `true`, the server MUST answer `row_count` and `totals` as `GET /items/{id}/tables/{table}/totals` answers them for the same `filter`.

**Tests:** `compliance/table-rows-mcp.test.ts › answers totals only when asked`.

### `tables/mcp-read-totals-unasked`

While a `marfa_read_rows` call names no `totals` or `totals` `false`, the server MUST NOT answer `row_count` or `totals`.

**Reason:** a total over a large table costs the server a pass over its rows, which a call that did not ask for it does not pay.

**Tests:** `compliance/table-rows-mcp.test.ts › answers totals only when asked`.

### `tables/mcp-read-budget`

When `marfa_read_rows` answers, the server MUST keep the answer's text within 40,000 characters.

**Reason:** a client cuts or drops a tool answer past its own limit, and the agent loses what the answer held.

**Tests:** `compliance/table-rows-mcp.test.ts › stops a page at the answer budget and continues by next_cursor`, `› reads only the columns named, as the page door does, and keeps the budget and the cut rules`.

### `tables/mcp-read-cursor-size`

When `marfa_read_rows` answers a `next_cursor`, the server MUST answer a cursor of at most 512 characters, however long the sort value of the last row it answers.

**Reason:** a row may sort on a text of 64 KiB, and a cursor that carried it would be larger than the answer budget.

**Tests:** `compliance/table-rows-mcp.test.ts › keeps next_cursor short and exact when rows sort on a 54,000-character value`.

### `tables/mcp-read-cursor-continues`

When `marfa_read_rows` answers a `next_cursor`, the server MUST answer a cursor that continues exactly after the last row it answers, skipping none and repeating none, as `tables/rows-cursor-continues` states for the page door.

**Tests:** `compliance/table-rows-mcp.test.ts › keeps next_cursor short and exact when rows sort on a 54,000-character value`.

### `tables/mcp-read-stopped`

If the rows a `marfa_read_rows` call selects do not all fit within 40,000 characters, and the first of them fits alone, then the server MUST answer fewer rows, ending with a `next_cursor` that continues after the last row it answers.

**Tests:** `compliance/table-rows-mcp.test.ts › stops a page at the answer budget and continues by next_cursor`.

### `tables/mcp-read-stopped-hint`

If a `marfa_read_rows` call answers fewer rows than it selected for the size of the answer, then the server MUST answer a `hint` that says the answer stopped early for its size and to pass `next_cursor` as `cursor`.

**Tests:** `compliance/table-rows-mcp.test.ts › stops a page at the answer budget and continues by next_cursor`.

### `tables/mcp-read-cut`

If the first row a `marfa_read_rows` call selects does not fit alone within 40,000 characters, and the call names no `group` or the row with its text cut fits beside the `groups`, then the server MUST answer that row alone with its longest text values cut, and name each cut value in `cut` with the row's `id`, the `column` and the `next_offset` to read from.

**Reason:** a row may hold up to 64 KiB of values, more than one answer holds.

**Tests:** `compliance/table-rows-mcp.test.ts › cuts the text of a row too long to fit and reads the rest by offset`, `› reads only the columns named, as the page door does, and keeps the budget and the cut rules`.

### `tables/mcp-read-cut-hint`

If a `marfa_read_rows` call answers a cut row, then the server MUST answer a `hint` that names `next_offset` as where to read the rest.

**Tests:** `compliance/table-rows-mcp.test.ts › cuts the text of a row too long to fit and reads the rest by offset`.

### `tables/mcp-read-cut-unstopped`

If a `marfa_read_rows` call answers a cut row, then the server MUST NOT answer a `hint` that the answer stopped early.

**Reason:** a cut row is read on by offset, and a stopped page by `next_cursor`, so one hint for both would send the agent the wrong way.

**Tests:** `compliance/table-rows-mcp.test.ts › cuts the text of a row too long to fit and reads the rest by offset`.

### `tables/mcp-read-cut-cursor`

If a `marfa_read_rows` call answers a cut row, then the server MUST answer `next_cursor` as the cursor that continues after that row, or `null` when no row follows it.

**Tests:** `compliance/table-rows-mcp.test.ts › cuts the text of a row too long to fit and reads the rest by offset`, `› keeps next_cursor short and exact when rows sort on a 54,000-character value`.

### `tables/mcp-read-column-part`

When `marfa_read_rows` names a `row`, a `column` and an `offset`, the server MUST answer the column's text of that row from that offset, with the `next_offset` to read from, or `null` when nothing is left.

**Tests:** `compliance/table-rows-mcp.test.ts › cuts the text of a row too long to fit and reads the rest by offset`.

### `tables/mcp-write-rows`

When `marfa_write_rows` names an item, a table and operations that all hold, the server MUST apply them as `POST /items/{id}/tables/{table}/rows` applies a batch.

**Tests:** `compliance/table-rows-mcp.test.ts › writes a batch through marfa_write_rows as the write door does`.

### `tables/mcp-write-answer`

When `marfa_write_rows` applies a batch, the server MUST answer the `batch`, `last_activity_at` and `results` that `POST /items/{id}/tables/{table}/rows` answers.

**Tests:** `compliance/table-rows-mcp.test.ts › writes a batch through marfa_write_rows as the write door does`.

### `tables/mcp-write-refused`

If a `marfa_write_rows` call names a batch that `POST /items/{id}/tables/{table}/rows` refuses, then the server MUST answer a tool error with the code, message and `details` that door answers, whether the batch is missing, null, an object, a string, a number or a list with a fault in it.

**Reason:** the checks are the door's, including a column whose value the key may not read, which the door refuses `403 forbidden`.

**Tests:** `compliance/table-rows-mcp.test.ts › refuses a batch as the write door does and writes none of it`, `› refuses a batch that is not a list as the write door does`, `› refuses %s in a row as the write door does and writes none of the batch`, `› refuses a row over 64 KiB as the write door does, saying a long text goes in a file item`.

### `tables/mcp-write-refused-nothing`

If a `marfa_write_rows` call names a batch that `POST /items/{id}/tables/{table}/rows` refuses, then the server MUST NOT write any operation of the batch.

**Tests:** `compliance/table-rows-mcp.test.ts › refuses a batch as the write door does and writes none of it`, `› refuses a batch that is not a list as the write door does`, `› refuses a column whose value the key may not read, as the write door does`, `› refuses %s in a row as the write door does and writes none of the batch`.

### `tables/mcp-write-limit`

If `operations` holds more than 200 operations, then the server MUST answer a tool error `validation_error` that names `operations`.

**Reason:** the answer names every operation's outcome, and 200 of them fit within one answer.

**Tests:** `compliance/table-rows-mcp.test.ts › refuses a batch of more than 200 operations`.

### `tables/mcp-write-limit-nothing`

If `operations` holds more than 200 operations, then the server MUST NOT write any of them.

**Tests:** `compliance/table-rows-mcp.test.ts › refuses a batch of more than 200 operations`.

### `tables/mcp-get-tables`

When `marfa_get` reads an item whose type declares tables, the server MUST answer under `tables` each table with its `name`, `label`, the names of its `columns` and its `row_count`, and no row.

**Tests:** `compliance/table-rows-mcp.test.ts › lists an item's tables with marfa_get and answers no row`.

### `tables/mcp-get-no-tables`

When `marfa_get` reads an item whose type declares no table, the server MUST NOT answer `tables` for it.

**Tests:** `compliance/table-rows-mcp.test.ts › leaves tables out of an item whose type declares none`.

### `tables/mcp-get-columns-cut`

If the items `marfa_get` reads do not fit within 40,000 characters once every field is cut, then the server MUST leave the `columns` out of the tables it lists before it leaves out an item.

**Reason:** a type holds up to 32 tables of 64 columns, and a table's name and `row_count` serve the agent where its columns do not fit.

**Tests:** `compliance/table-rows-mcp.test.ts › leaves the columns out of the listed tables before it leaves out an item`.

## Activity

### `tables/last-activity`

The server MUST answer on an item `last_activity_at`, the later of when the item was last written, other than by an extension write (`items/extension-last-activity`) or a change to its `read_only_reason` alone (`items/read-only-reason-activity`), and when a row of it last changed.

**Reason:** a conversation lists by its latest message, and a new row leaves `updated_at` and `version` alone.

**Tests:** `compliance/table-rows-lifecycle.test.ts › moves last_activity_at, and not updated_at or version, when a row changes`.

### `tables/rows-leave-item`

When a batch changes rows, the server MUST leave the item's `updated_at` and `version` as they were.

**Tests:** `compliance/table-rows-lifecycle.test.ts › moves last_activity_at, and not updated_at or version, when a row changes`.

### `tables/last-activity-sort`

When `GET /items` names `sort` `last_activity_at`, the server MUST answer the items by `last_activity_at` in the `direction` it names, a tie by item ID in the same direction.

**Tests:** `compliance/table-rows-lifecycle.test.ts › lists items by last_activity_at`, `correctness/pagination.test.ts › orders a listing by last_activity_at, a tie by id in the same direction, and pages through the tie`.

## Announcing rows

### `tables/rows-event`

When a batch changes at least one row, the server MUST announce one `rows.changed` naming the `item` by `id`, `type` and `source`, the `table`, the `batch`, the batch's time as `last_activity_at`, and in `rows` each row the batch changed, as `{ "id", "values", "version" }` as the batch left it or `{ "id", "deleted": true }`.

**Reason:** a device applies a batch from one event on the one cursor, without a read; each row's `updated_at` is the event's `last_activity_at`, which an item that held a later `last_activity_at` keeps (`tables/last-activity`).

**Tests:** `compliance/table-rows-events.test.ts › announces one rows.changed per batch to a stream and a webhook`.

### `tables/rows-event-none`

When a batch changes no row, the server MUST NOT announce `rows.changed`.

**Tests:** `compliance/table-rows-events.test.ts › announces nothing for a batch that changes nothing`.

### `tables/rows-event-cap`

When the rows a batch changed hold more than 65536 bytes of values, the server MUST carry `rows` in its `rows.changed` as `{ "id" }` or `{ "id", "deleted": true }` alone, with `values_included` `false`.

**Reason:** an event stays small for every stream and webhook it reaches, and a device reads the rows it lacks.

**Tests:** `compliance/table-rows-events.test.ts › carries ids alone past the event's byte cap`.

### `tables/rows-event-reach`

If a key may not read an item's type, or a stream's source filter hides the item, then the server MUST NOT send that key's stream or webhook the item's `rows.changed`.

**Tests:** `compliance/table-rows-events.test.ts › announces one rows.changed per batch to a stream and a webhook`, `› sends no rows.changed to a stream whose source filter hides the item`.

### `tables/rows-event-type-filter`

When a stream or a webhook names a type filter, the server MUST send it only the `rows.changed` of items the filter selects.

**Tests:** `compliance/table-rows-events.test.ts › sends rows.changed only where a type filter selects the item`.

### `tables/rows-event-withheld`

When a `rows.changed` carries a row holding in a column of type `item` the id of an item of a type the receiving key may not read, the server MUST send the row without the column in `values` and with the column named in `withheld`.

**Tests:** `compliance/table-rows-events.test.ts › withholds an item column's id from a stream that may not read the item`.

### `tables/rows-event-copy-sent`

While a stream is a copy stream, the server MUST send it the `rows.changed` of each item whose type the credential may read, whatever the source filter.

**Reason:** a device holds the tables of the items its copy holds (`device/table-hold`), and its copy can hold an item the source filter leaves out (`reach/frame-excluded`).

**Tests:** `compliance/table-rows-events.test.ts › sends rows.changed on a copy stream, for an item the source filter leaves out too`.

## The change log and undo

A table keeps a change log: each batch that changed at least one of its rows, with each row as it stood before the batch, for `row_log_retention_days`. An undo is itself a batch, so undoing an undo redoes the batch it undid. A row stands as a batch left it while no later batch has changed it, or every later batch that did has been undone, newest first; a row the batch deleted stands as it left it while the table holds no row with its id. The doors are `POST /items/{id}/tables/{table}/batches/{batch}/undo` and `GET /items/{id}/tables/{table}/batches`.

### `tables/undo`

When a caller sends `POST /items/{id}/tables/{table}/batches/{batch}/undo` and every row the batch changed stands as the batch left it or as it was before the batch, a number being the same when it reads as the same value, the server MUST leave each of those rows as it was before the batch.

**Reason:** a person takes back a write whole, one batch at a time, from the newest. A later write that sets `1.0` where the batch replaced a `1` left the row as it was.

**Tests:** `compliance/table-rows-undo.test.ts › undoes a batch, putting back rows it replaced, patched and deleted and removing rows it created`, `› undoes a batch where a later batch left a row as it was before the batch`, `› undoes a run of batches newest first, and redoes them oldest first`, `› undoes an earlier batch once a later batch that left its rows as it found them is undone`, `› undoes a batch where a later batch left a row as it was before the batch, the number written another way`.

### `tables/undo-answer`

When an undo changes at least one row, the server MUST answer `200` with the undo's own UUIDv7 in `batch`, the batch it undid in `undoes`, the undo's time in `last_activity_at`, and in `results` each row the undone batch changed, by `id` ascending, with its `outcome`.

**Tests:** `compliance/table-rows-undo.test.ts › answers each row of the undone batch in id order with its outcome, and moves last_activity_at`.

### `tables/undo-answer-rows`

When an undo answers a row in `results` with the `outcome` `created` or `replaced`, the server MUST carry beside the outcome the row's `version`, its `fingerprint` and its `values` as the undo left them.

**Reason:** an undo is a write its writer counts as its own, and after a restore that lost it the writer puts back the row from what the answer told it. A later read shows what the row holds then, not what the undo made. An undo that would put back a value withheld from the key is refused (`tables/undo-withheld`), so the key may read every value it answers and the fingerprint is the row's.

**Tests:** `compliance/table-rows-undo.test.ts › answers the version, fingerprint and values each row it puts back holds after it, null for each of a row it removes, and replays them as first answered`.

### `tables/undo-answer-removed`

When an undo answers a row in `results` with the `outcome` `deleted`, the server MUST carry beside the outcome `version`, `fingerprint` and `values` each as `null`.

**Reason:** the undo removed the row, and a writer that puts back what a restore lost puts back its absence.

**Tests:** `compliance/table-rows-undo.test.ts › answers the version, fingerprint and values each row it puts back holds after it, null for each of a row it removes, and replays them as first answered`.

### `tables/undo-outcomes`

The server MUST answer the `outcome` of a row in an undo as `created` where it puts back a row the batch deleted, `replaced` where it puts back values the batch changed, `deleted` where it removes a row the batch created, and `unchanged` where the row already stands as it was before the batch.

**Tests:** `compliance/table-rows-undo.test.ts › answers each row of the undone batch in id order with its outcome, and moves last_activity_at`, `› undoes a batch where a later batch left a row as it was before the batch`, `› undoes a batch where a later batch left a row as it was before the batch, the number written another way`.

### `tables/undo-nothing`

When every row an undone batch changed already stands as it was before the batch, the server MUST answer `batch` `null`.

**Reason:** an undo sent again after a lost answer changes nothing.

**Tests:** `compliance/table-rows-undo.test.ts › answers batch null for an undo sent again, changing nothing`.

### `tables/undo-redo`

When the batch an undo names is itself an undo, the server MUST undo it as any batch, leaving each row as the batch that undo undid left it.

**Reason:** redo is the undo of an undo, so one door and one log serve both.

**Tests:** `compliance/table-rows-undo.test.ts › redoes a batch by undoing its undo, and undoes it again`, `› undoes a run of batches newest first, and redoes them oldest first`.

### `tables/undo-conflict`

If a row the undone batch changed stands neither as the batch left it nor as it was before the batch, then the server MUST answer `409 undo_conflict` naming each such row by `id` in `details.rows`.

**Reason:** a later batch changed the row, and an undo over it would drop that work. Undoing the later batches first, newest first, clears the way.

**Tests:** `compliance/table-rows-undo.test.ts › refuses an undo where a later batch changed a row, naming the rows, and changes nothing`, `› takes a row the batch deleted as standing while the table holds no row with its id`.

### `tables/undo-all-or-none`

If the server refuses an undo, then the server MUST change none of the rows of the batch it names.

**Tests:** `compliance/table-rows-undo.test.ts › refuses an undo where a later batch changed a row, naming the rows, and changes nothing`, `› refuses an undo of a row holding a value the key may not read, and removes a created row holding one`, `› refuses an undo to a key that may not read a value a row held before or after the batch, whatever the row holds now`.

### `tables/undo-values-kept`

When an undo puts back a row's values, the server MUST put them back as they were before the batch, whatever the table's columns declare since.

**Reason:** an undo recovers what a person had, as `tables/change-forced` keeps values the declaration no longer takes.

**Tests:** `compliance/table-rows-undo.test.ts › puts back values in a column the type has since removed`.

### `tables/undo-not-found`

If an undo names a batch that the change log of the item's table does not hold, then the server MUST answer `404 batch_not_found`.

**Reason:** a batch of another table, an id no batch has and a batch past `row_log_retention_days` read alike.

**Tests:** `compliance/table-rows-undo.test.ts › answers batch_not_found for a batch of another table or item, and an id no batch has`, `compliance/table-rows-retention.test.ts › removes the batches older than row_log_retention_days at the next table-row-cleanup run, and keeps the newer`, `compliance/table-rows-archive.test.ts › logs no batch for the rows a restore writes, so an undo of its last_batch answers batch_not_found`.

### `tables/undo-write-access`

If a key that may read an item's type and not write it sends an undo, then the server MUST answer `403 type_not_permitted`.

**Tests:** `compliance/table-rows-undo.test.ts › refuses an undo by a key that may read and not write, and on an item in the bin, and undoes once the item is back`.

### `tables/undo-bin`

When an undo names an item in the bin whose type the key may read, the server MUST answer `404 item_not_found` with `details` of exactly `{ "trashed": true }`.

**Tests:** `compliance/table-rows-undo.test.ts › refuses an undo by a key that may read and not write, and on an item in the bin, and undoes once the item is back`.

### `tables/undo-restored`

When an item has come back from the bin, the server MUST undo a batch of its tables that the change log holds.

**Reason:** the bin keeps an item's rows, and their change log with them.

**Tests:** `compliance/table-rows-undo.test.ts › refuses an undo by a key that may read and not write, and on an item in the bin, and undoes once the item is back`.

### `tables/undo-withheld`

If an undo names a batch that changed a row it did not create, and the row holds now, held before the batch or held after it a value the server would withhold from the undoing key on a read of the row, then the server MUST answer `403 forbidden` with `details.row` naming the row and `details.column` naming the column, whatever else it would answer for the row.

**Reason:** whether an undo puts a row back, finds it unchanged or refuses it as changed since turns on the values it compares, so an answer that differed would tell the key which item a withheld value names. A put back or replaced value is also a reference the key cannot see, which `tables/rows-withheld-write` refuses to a write. A row the batch created is removed or left by whether it is there alone (`tables/undo-withheld-delete`).

**Tests:** `compliance/table-rows-undo.test.ts › refuses an undo of a row holding a value the key may not read, and removes a created row holding one`, `› refuses an undo to a key that may not read a value a row held before or after the batch, whatever the row holds now`.

### `tables/undo-withheld-delete`

When an undo removes a row the undone batch created, the server MUST remove it whatever value it holds that the server would withhold from the undoing key.

**Reason:** removing the row leaves alone the item its value names, as `tables/rows-withheld-delete` allows a delete.

**Tests:** `compliance/table-rows-undo.test.ts › refuses an undo of a row holding a value the key may not read, and removes a created row holding one`.

### `tables/undo-event`

When an undo changes at least one row, the server MUST announce one `rows.changed` with the fields `tables/rows-event` names, and the batch it undid in `undoes`.

**Reason:** a device applies an undo as any batch, and an app can show which write it took back.

**Tests:** `compliance/table-rows-undo.test.ts › announces one rows.changed for an undo naming the batch it undid, and nothing for an undo that changes nothing`.

### `tables/undo-event-none`

When an undo changes no row, the server MUST NOT announce `rows.changed`.

**Tests:** `compliance/table-rows-undo.test.ts › announces one rows.changed for an undo naming the batch it undid, and nothing for an undo that changes nothing`.

### `tables/batches-list`

When a caller that may read an item sends `GET /items/{id}/tables/{table}/batches`, the server MUST answer in `data` the batches the table's change log holds, newest first, each with its `id`, `at`, `rows`, the number of rows it changed, and `undoes`, the batch it undid or `null`.

**Reason:** a person finds the write to take back, such as the one that deleted a row last week, from when it was made and how much it changed.

**Tests:** `compliance/table-rows-undo.test.ts › lists the table's batches newest first, with the rows each changed and what it undid`.

### `tables/batches-page`

When a caller sends `GET /items/{id}/tables/{table}/batches`, the server MUST answer at most `limit` batches, 100 where it names none, with a `next_cursor` that continues the page while more remain.

**Tests:** `compliance/table-rows-undo.test.ts › pages the batches by a signed cursor, and refuses a limit or cursor it did not answer`.

### `tables/batches-limit`

If a listing of batches names a `limit` that is not a whole number from 1 to 1000, then the server MUST answer `400 validation_error` naming `limit`.

**Tests:** `compliance/table-rows-undo.test.ts › pages the batches by a signed cursor, and refuses a limit or cursor it did not answer`.

### `tables/batches-cursor`

If a listing of batches names a `cursor` that was not answered for the same item and table, then the server MUST answer `400 validation_error` naming `cursor`.

**Tests:** `compliance/table-rows-undo.test.ts › pages the batches by a signed cursor, and refuses a limit or cursor it did not answer`.

### `tables/log-retention`

Where `row_log_retention_days` is positive, when the `table-row-cleanup` job runs, the server MUST remove from the change logs every batch made more than that many days before, oldest first, and stop at the first batch, in any table, whose stored time does not read.

**Reason:** the log is for taking back recent writes, not a history, and an old batch could no longer be undone over what came after it anyway. The batches of every table are removed in the order they were made, so one whose time does not read keeps itself and every later batch of every table.

**Tests:** `compliance/table-rows-retention.test.ts › removes the batches older than row_log_retention_days at the next table-row-cleanup run, and keeps the newer`, `› keeps a batch whose stored time does not read and every batch after it, and removes the older batches before it`, `› keeps the later batches of every table behind a batch whose stored time does not read`.

### `tables/log-retention-zero`

Where `row_log_retention_days` is 0, the server MUST NOT remove a batch from a change log by its age.

**Tests:** `compliance/table-rows-retention.test.ts › keeps every batch while row_log_retention_days is 0, however far the clock moves`.

## Rows and the life of an item

### `tables/purge-rows`

When the server purges an item, the server MUST remove its rows through the `table-row-cleanup` housekeeping job, a page at a time.

**Reason:** removing a large table in one statement would hold every other write behind it.

**Tests:** `compliance/table-rows-lifecycle.test.ts › removes a purged item's rows in pages, answering other requests meanwhile`.

### `tables/orphan-rows`

While a type is unregistered, the server MUST answer `GET /items/{id}/tables` for an item of it with an empty `data`.

**Reason:** a forced delete keeps the items (`types/delete-force`), and the rows of an item with no type to declare its tables answer to no table.

**Tests:** `compliance/table-rows-lifecycle.test.ts › keeps the rows of an item whose type a forced delete removed, answering no table until the type is registered again`.

### `tables/orphan-table-operations`

While a type is unregistered, the server MUST answer each door under `/items/{id}/tables/{table}` for an item of it with `404 table_not_found`.

**Tests:** `compliance/table-rows-lifecycle.test.ts › keeps the rows of an item whose type a forced delete removed, answering no table until the type is registered again`.

### `tables/orphan-rows-kept`

While a type is unregistered, the server MUST keep the rows of its items.

**Tests:** `compliance/table-rows-lifecycle.test.ts › keeps the rows of an item whose type a forced delete removed, answering no table until the type is registered again`.

### `tables/orphan-rows-returned`

When a type that was unregistered is registered again and declares a table, the server MUST answer the rows its items kept in that table.

**Tests:** `compliance/table-rows-lifecycle.test.ts › keeps the rows of an item whose type a forced delete removed, answering no table until the type is registered again`.

### `tables/orphan-rows-archive`

When `GET /export?format=archive` carries an item whose type is unregistered, the server MUST carry each row the item holds in `rows.ndjson.gz`.

**Tests:** `compliance/table-rows-lifecycle.test.ts › keeps the rows of an item whose type a forced delete removed, answering no table until the type is registered again`.

### `tables/move-refused`

If `POST /types/{id}/move` or a retype of an item would leave an item in a type that neither declares nor keeps under `tables/own-table-listed` a table the item holds rows in, then the server MUST answer `409 type_move_blocked` naming those tables in `details.tables`.

**Reason:** a move never drops what a person made.

**Tests:** `compliance/table-rows-lifecycle.test.ts › refuses a type move and a retype whose target does not declare the tables an item holds`, `compliance/table-rows-own.test.ts › refuses a retype of an item holding rows to a type that keeps no table, and takes one to a type that does`.

### `tables/change-in-use`

If `PUT /types/{id}` without `force=true` would remove a table that holds rows, remove a column that holds a value, or change the `type` of a column that holds a value, then the server MUST answer `409 type_in_use` naming each in `details.tables`, as `<table>` or `<table>.<column>`.

**Reason:** removing what rows hold follows how deleting a type that has items is refused unless forced.

**Tests:** `compliance/table-rows-lifecycle.test.ts › refuses to remove a table or a column that holds rows unless forced, and keeps the rows when forced`.

### `tables/change-forced`

When `PUT /types/{id}` names `force=true`, the server MUST keep every row and value it would refuse to remove under `tables/change-in-use` or `tables/own-change-in-use`, as it is.

**Tests:** `compliance/table-rows-lifecycle.test.ts › refuses to remove a table or a column that holds rows unless forced, and keeps the rows when forced`, `compliance/table-rows-own.test.ts › refuses a replacement that takes a type away from core.table while its items hold rows in the table they keep, unless forced`.

### `tables/change-tightened`

When `PUT /types/{id}` without `force=true` tightens a column that holds values, by making it `required`, narrowing its `enum_values`, lowering its `max_length` or `maximum`, raising its `minimum` or adding a `format`, the server MUST take the replacement.

**Reason:** only a removed table, a removed column and a changed column `type` take rows' data away (`tables/change-in-use`).

**Tests:** `compliance/table-rows-lifecycle.test.ts › takes a replacement that tightens a column without force, keeps the values rows hold, and judges a later patch by the columns it names and a later put by the whole row`.

### `tables/change-tightened-kept`

When `PUT /types/{id}` tightens a column that holds values, as `tables/change-tightened` lists, the server MUST keep each value the rows hold as it is.

**Reason:** a row keeps what it holds, and the next write judges it (`tables/tightened-patch`, `tables/tightened-put`).

**Tests:** `compliance/table-rows-lifecycle.test.ts › takes a replacement that tightens a column without force, keeps the values rows hold, and judges a later patch by the columns it names and a later put by the whole row`.

### `tables/tightened-patch`

When a `patch` names a row that holds a value its column does not admit, or that lacks a value its column requires, the server MUST judge only the columns the `patch` names.

**Tests:** `compliance/table-rows-lifecycle.test.ts › takes a replacement that tightens a column without force, keeps the values rows hold, and judges a later patch by the columns it names and a later put by the whole row`.

### `tables/tightened-put`

When a `put` names a row that holds a value its column does not admit, or that lacks a value its column requires, the server MUST judge every column of the row as it judges a `put` of any row, and answer `400 validation_error` naming `operations.<index>.values.<column>` while a value breaks its column.

**Reason:** a `put` is the whole row, so the values it sends again are the row's values, and a value its column does not admit stays until the `put` sends one that it does.

**Tests:** `compliance/table-rows-lifecycle.test.ts › takes a replacement that tightens a column without force, keeps the values rows hold, and judges a later patch by the columns it names and a later put by the whole row`.

### `tables/save-type-change-in-use`

If a `marfa_save_type` call with `action` `change` would remove a table that holds rows, remove a column that holds a value, or change the `type` of a column that holds a value, then the server MUST answer a tool error with code `type_in_use` naming each in `details.tables`, as `<table>` or `<table>.<column>`.

**Reason:** the tool takes no `force`, so it never removes what rows hold.

**Tests:** `compliance/table-rows-lifecycle.test.ts › refuses a marfa_save_type change that removes what rows hold`.

### `tables/save-type-change-kept`

If the server refuses a `marfa_save_type` call under `tables/save-type-change-in-use`, then the server MUST leave the type as it was.

**Tests:** `compliance/table-rows-lifecycle.test.ts › refuses a marfa_save_type change that removes what rows hold`.

### `tables/delete-constrained`

If `DELETE /types/{id}` without `force=true` names a type that a column's `type_constraints` names, then the server MUST answer `409 type_in_use` naming each such column in `details.columns`, as `<type>.<table>.<column>`.

**Tests:** `compliance/table-rows-lifecycle.test.ts › refuses to delete a type a column constrains to unless forced`.

## Rows of a table a person keeps

An item of `core.table`, or of a type below it, keeps one table of its own, named `table`, whose columns are the item's `columns` property. Every row door under `/items/{id}/tables/table` works for it as for a table a type declares, with those columns.

### `tables/own-table-listed`

When a caller that may read an item of `core.table`, or of a type below it, sends `GET /items/{id}/tables`, the server MUST answer in `data` a table named `table`, labeled `Table`, with its `row_count`, `bytes`, `last_batch` and `changed_at`.

**Tests:** `compliance/table-rows-own.test.ts › lists the table an item keeps, with what it holds`.

### `tables/own-rows-write`

When a caller that may write an item of `core.table`, or of a type below it, sends `POST /items/{id}/tables/table/rows` with operations that all hold under the item's `columns`, the server MUST answer `200` with `results` as `tables/rows-write` answers.

**Tests:** `compliance/table-rows-own.test.ts › writes rows against the item's columns, answering each operation in order`.

### `tables/own-rows-refused`

If an operation of `POST /items/{id}/tables/table/rows` on an item of `core.table`, or of a type below it, sends a value that breaks the item's `columns`, then the server MUST answer `400 validation_error` naming `operations.<index>.values.<column>`.

**Tests:** `compliance/table-rows-own.test.ts › refuses a value the item's columns do not take, and writes nothing`.

### `tables/own-rows-refused-none`

When the server refuses a batch under `tables/own-rows-refused`, the server MUST write no row of the batch.

**Tests:** `compliance/table-rows-own.test.ts › refuses a value the item's columns do not take, and writes nothing`.

### `tables/own-rows-read`

When a caller that may read an item of `core.table`, or of a type below it, sends `GET /items/{id}/tables/table/rows` or `GET /items/{id}/tables/table/rows/{row}`, the server MUST answer the rows the item holds, filtered and sorted by the item's `columns`.

**Tests:** `compliance/table-rows-own.test.ts › reads, filters and sorts rows by the item's columns`.

### `tables/own-rows-totals`

When a caller sends `GET /items/{id}/tables/table/totals` for an item of `core.table`, or of a type below it, the server MUST answer in `totals`, for each column of the item's `columns` that names `adds_up`, its total as `tables/totals` answers.

**Tests:** `compliance/table-rows-own.test.ts › totals the columns the item says add up`.

### `tables/own-rows-event`

When a batch changes at least one row of an item of `core.table`, or of a type below it, the server MUST announce one `rows.changed` naming the `table` `table`, as `tables/rows-event` announces.

**Tests:** `compliance/table-rows-own.test.ts › announces a rows.changed for a batch on the table an item keeps`.

### `tables/own-rows-withheld`

When a row of an item of `core.table`, or of a type below it, holds in a column of type `item` the id of an item the reading key may not read, the server MUST answer the row as `tables/rows-item-withheld` does.

**Tests:** `compliance/table-rows-own.test.ts › withholds an item column's id from a key that may not read the item, in a read and an event`.

### `tables/own-rows-event-withheld`

When a `rows.changed` carries a row of an item of `core.table`, or of a type below it, holding in a column of type `item` the id of an item the receiving key may not read, the server MUST send the row as `tables/rows-event-withheld` does.

**Tests:** `compliance/table-rows-own.test.ts › withholds an item column's id from a key that may not read the item, in a read and an event`.

### `tables/own-rows-follow`

When a caller updates the `columns` of an item of `core.table`, or of a type below it, the server MUST judge the next row batch on the item by the updated columns.

**Tests:** `compliance/table-rows-own.test.ts › judges rows by the columns as last updated`.

### `tables/own-rows-kept`

When a key holding `schema.write` removes a column from an item of `core.table`, or of a type below it, or changes a column's `type`, the server MUST keep every row and value the item holds, as `tables/change-forced` does for a type.

**Reason:** a change to the columns never drops what a person made, and a retyped or removed `item` column keeps being withheld from a key that may not read the item it names (`tables/rows-item-origin`).

**Tests:** `compliance/table-rows-own.test.ts › keeps every row and value when a column is removed or retyped, and keeps withholding an item id`.

### `tables/own-delete-constrained`

If `DELETE /types/{id}` without `force=true` names a type that a column of an item of `core.table`, or of a type below it, names in `type_constraints`, then the server MUST answer `409 type_in_use` naming each such column in `details.columns`, as `<item>.table.<column>`, or as `<type>.table.<column>` where the caller may not read the item's type.

**Tests:** `compliance/table-rows-own.test.ts › refuses to delete a type an item's column constrains to unless forced`.

### `tables/own-name-reserved`

If `POST /types` or `PUT /types/{id}` gives a type that is `core.table` or is below it a table named `table`, then the server MUST answer `400 invalid_schema` naming `tables.table`.

**Reason:** an item of such a type keeps its own table under that name.

**Tests:** `compliance/table-rows-own.test.ts › refuses a type below core.table that declares a table named table`.

### `tables/own-name-reserved-below`

If `PUT /types/{id}` would place a type at or below `core.table` while a type below it declares a table named `table`, then the server MUST answer `400 invalid_schema` naming the type's `parent`.

**Reason:** every type below `core.table` keeps its own table under that name, so a type brought there by its ancestor is judged as one registered there is (`tables/own-name-reserved`).

**Tests:** `compliance/table-rows-own.test.ts › refuses a replacement that places a type under core.table while a type below it declares a table named table`.

### `tables/own-columns-reparented`

If `PUT /types/{id}` would place a type at or below `core.table` while an item of it, or of a type below it, holds `columns` that break a rule `tables/own-columns-refused` names other than `tables/item-unregistered` naming a type that is not registered, and other than `enum_values` on a column that is not an enum, then the server MUST answer `400 invalid_schema` naming the type's `parent`.

**Reason:** an item there keeps its own table from its `columns` (`tables/own-table-listed`), so they are held to the rules a write of them is. A list an item already holds on a column that does not check it is data a person wrote (`tables/own-columns-enum-values-kept`).

**Tests:** `compliance/table-rows-own.test.ts › refuses a replacement that places a type under core.table while its items hold columns a table cannot take`, `› takes a type under core.table whose items name an unregistered type in a column, and refuses one whose column has an empty type_constraints`, `compliance/table-own-columns.test.ts › refuses enum_values on a column that is new or changed and not an enum, and takes the columns an item keeps`.

### `tables/own-order-reparented`

If `PUT /types/{id}` would place a type at or below `core.table` while an item of it, or of a type below it, that would declare no `order` field holds, with or without `columns`, an `order` that `tables/own-order-column` would refuse of it, then the server MUST answer `400 invalid_schema` naming the type's `parent`.

**Reason:** an item there would read its `order` as its own table's, so the server refuses the replacement as it refuses a write that would leave an `order` naming no column (`tables/own-order-column`). `force=true` does not take it, as it does not take columns under `tables/own-columns-reparented`, and no item's `order` is cleared.

**Tests:** `compliance/table-own-order.test.ts › refuses placing a type under core.table while an item's order names none of its columns`, `› refuses placing a type under core.table while an item holds an order and no columns`.

### `tables/own-order-field-dropped`

If `PUT /types/{id}` would leave a type already below `core.table` that declares or inherits an `order` field without one while an item of that type holds an `order` that `tables/own-order-column` would then refuse of it, then the server MUST answer `400 invalid_schema` naming `fields.order`.

**Reason:** without the field the item's `order` would name the column its table is ordered by, so the server refuses the replacement as it refuses a write that would leave an `order` naming no column (`tables/own-order-column`). `force=true` does not take it, and no item's `order` is cleared, as for columns under `tables/own-columns-reparented`.

**Tests:** `compliance/table-own-order.test.ts › refuses dropping an order field while an item below holds an order that names none of its columns`.

### `tables/own-change-in-use`

If `PUT /types/{id}` without `force=true` would leave an item that holds rows in the table it keeps under `tables/own-table-listed` with no table of that name, or with one whose column of the same name has another `type` where a row holds a value, then the server MUST answer `409 type_in_use` naming each in `details.tables`, as `table` or `table.<column>`.

**Reason:** taking a type away from `core.table` hides the rows its items keep, as removing a table a type declares does (`tables/change-in-use`).

**Tests:** `compliance/table-rows-own.test.ts › refuses a replacement that takes a type away from core.table while its items hold rows in the table they keep, unless forced`, `› refuses a replacement that judges rows an item keeps by a table its type declares in their place, unless the column types agree`.

### `tables/own-rows-undo`

When a caller sends `POST /items/{id}/tables/table/batches/{batch}/undo` for an item of `core.table`, or of a type below it, the server MUST undo the batch as `tables/undo` does for a table a type declares, and answer as `tables/undo-answer` does.

**Tests:** `compliance/table-rows-own.test.ts › undoes and redoes a batch on the table an item keeps, and lists its batches`.

### `tables/own-rows-batches`

When a caller that may read an item of `core.table`, or of a type below it, sends `GET /items/{id}/tables/table/batches`, the server MUST answer the batches the table's change log holds as `tables/batches-list` does.

**Tests:** `compliance/table-rows-own.test.ts › undoes and redoes a batch on the table an item keeps, and lists its batches`.

### `tables/own-mcp-get-tables`

When `marfa_get` reads an item of `core.table`, or of a type below it, the server MUST answer under `tables` the table named `table`, as `tables/mcp-get-tables` answers a declared one, with the names of the item's `columns`.

**Tests:** `compliance/table-rows-own.test.ts › lists the table an item keeps with marfa_get, and reads and writes its rows through MCP`.

### `tables/own-mcp-rows`

When `marfa_read_rows` or `marfa_write_rows` names an item of `core.table`, or of a type below it, and the table `table`, the server MUST read or write the rows as `tables/mcp-read-rows` and `tables/mcp-write-rows` state, judged by the item's `columns`.

**Tests:** `compliance/table-rows-own.test.ts › lists the table an item keeps with marfa_get, and reads and writes its rows through MCP`.

### `tables/own-archive-rows`

When `GET /export?format=archive` carries an item of `core.table`, or of a type below it, that holds rows, the server MUST carry in `rows.ndjson.gz` one line for each row, with `table` `table`, as `tables/archive-rows` states.

**Tests:** `compliance/table-own-restore.test.ts › exports and restores the rows of an item of core.table, as unlogged rows that a later write can undo`.

### `tables/own-restore-rows`

When `POST /restore` writes an item of `core.table`, or of a type below it, the server MUST write each of its rows that `rows.ndjson.gz` holds, as `tables/restore-rows` states, and answer the table on `GET /items/{id}/tables` with the `row_count` and `bytes` of the rows written.

**Tests:** `compliance/table-own-restore.test.ts › exports and restores the rows of an item of core.table, as unlogged rows that a later write can undo`.

### `tables/own-restore-rows-unlogged`

When `POST /restore` writes the rows of the table an item of `core.table`, or of a type below it, keeps, the server MUST add no batch to the table's change log, as `tables/restore-rows-unlogged` states.

**Tests:** `compliance/table-own-restore.test.ts › exports and restores the rows of an item of core.table, as unlogged rows that a later write can undo`.

### `tables/own-restore-rows-undo`

When an undo names a batch that changed a row `POST /restore` wrote to the table an item of `core.table`, or of a type below it, keeps, the server MUST put the row back as the restore wrote it, as `tables/restore-rows-undo` states.

**Tests:** `compliance/table-own-restore.test.ts › exports and restores the rows of an item of core.table, as unlogged rows that a later write can undo`.

## Rows in an archive

An archive carries rows in `rows.ndjson.gz`, one line per row. A line is `{ "item_id", "table", "id", "values", "refs"?, "updated_at", "version" }`. An archive at version 5 or earlier carries no `version` on a line.

### `tables/archive-rows`

When `GET /export?format=archive` carries an item, the server MUST carry in `rows.ndjson.gz` one line for each row the item holds, in every table that holds a row.

**Reason:** a forced change keeps the rows of a table a type no longer declares (`tables/change-forced`), and a backup is the same archive, so a table the type does not declare now is carried too.

**Tests:** `compliance/table-rows-archive.test.ts › carries each row of a carried item in rows.ndjson.gz, in table and id order, and counts them in row_count`, `› carries a row of a table its type no longer declares, and a value its column no longer takes, and restores both as held`.

### `tables/archive-row-line`

The server MUST write each line of `rows.ndjson.gz` as an object holding the row's `item_id`, `table`, `id`, `values`, `updated_at` and `version`.

**Reason:** this is all a row holds. A row records no time it was created, and carries no batch, because the change log stays out of an archive and a restored batch would name nothing the instance records.

**Tests:** `compliance/table-rows-archive.test.ts › carries a row's item_id, table, id, values, updated_at and version, and in refs the columns written as an item's id`.

### `tables/archive-row-refs`

When a row holds a value written to a column of type `item` (`tables/rows-item-origin`), the server MUST name that column in the line's `refs`, and leave `refs` out of a line that names none.

**Reason:** a value is withheld by how it was written and not by what its column is now, so a restore needs the mark to keep withholding it.

**Tests:** `compliance/table-rows-archive.test.ts › carries a row's item_id, table, id, values, updated_at and version, and in refs the columns written as an item's id`.

### `tables/archive-rows-order`

The server MUST write the lines of `rows.ndjson.gz` in ascending order of `item_id`, then `table`, then `id`.

**Reason:** comparing adjacent lines detects repeated or out-of-order rows without holding a table's IDs.

**Tests:** `compliance/table-rows-archive.test.ts › carries each row of a carried item in rows.ndjson.gz, in table and id order, and counts them in row_count`.

### `tables/archive-row-withheld`

When the credential requesting `GET /export?format=archive` may not read a row's value under `tables/rows-item-withheld`, the server MUST carry the row without that value and without naming its column in `refs`.

**Reason:** an archive holds only what its credential may read, as a read of the row does.

**Tests:** `compliance/table-rows-archive.test.ts › leaves out of an archive a value the exporting key may not read, and its mark`, `compliance/table-rows-lifecycle.test.ts › withholds an item id written while the column was a string from a key that may not read the item, before and after the server records it, and shows it to a key that reads every type`.

### `tables/archive-rows-shape-free`

When `GET /export?format=archive` carries a row of a table its item's type does not declare, or a value its column does not take, the server MUST NOT refuse the export for it.

**Reason:** a forced change leaves such rows (`tables/change-forced`), and an instance that held one could not be backed up.

**Tests:** `compliance/table-rows-archive.test.ts › carries a row of a table its type no longer declares, and a value its column no longer takes, and restores both as held`.

### `tables/restore-rows`

When `POST /restore` writes an item, the server MUST write each row that `rows.ndjson.gz` holds for it, with its `table`, `id`, `values` and `updated_at` as the line holds them.

**Tests:** `compliance/table-rows-archive.test.ts › restores each row with its values, refs and updated_at, and the tables' row counts and bytes`.

### `tables/restore-row-version`

When `POST /restore` writes a row from an archive at version 6 or later, the server MUST give the row the `version` its line holds.

**Reason:** a reader that read the row before the export finds the version it read, so its versioned delete lands where the row is as it saw it.

**Tests:** `compliance/table-rows-archive.test.ts › keeps each row's version through a restore, and gives later writes greater ones`.

### `tables/restore-row-version-above`

When `POST /restore` has written rows, the server MUST give each later write a `version` greater than every `version` it wrote.

**Reason:** the instance that wrote the archive may have had a clock ahead of this one, and a version given twice would pass one row's state off as another's.

**Tests:** `compliance/table-rows-archive.test.ts › keeps each row's version through a restore, and gives later writes greater ones`.

### `tables/restore-row-version-absent`

When `POST /restore` writes a row from an archive at version 5 or earlier, the server MUST give the row a new `version` as `tables/row-version` states.

**Reason:** such an archive carries no row version.

**Tests:** `compliance/table-rows-archive.test.ts › gives each row of a version 5 archive a version`.

### `tables/restore-rows-refs`

When `POST /restore` writes a row, the server MUST withhold under `tables/rows-item-origin` each value whose column the line names in `refs`.

**Tests:** `compliance/table-rows-archive.test.ts › restores each row with its values, refs and updated_at, and the tables' row counts and bytes`.

### `tables/restore-rows-shape-free`

When `POST /restore` writes a row, the server MUST NOT refuse it because its item's type does not declare its table, its values name a column the table does not declare, or a value is not one its column takes.

**Reason:** the archive holds rows as the instance it came from held them, and an export carries such rows (`tables/archive-rows-shape-free`).

**Tests:** `compliance/table-rows-archive.test.ts › carries a row of a table its type no longer declares, and a value its column no longer takes, and restores both as held`.

### `tables/restore-rows-summary`

When `POST /restore` writes rows to a table its item's type declares, the server MUST answer that table on `GET /items/{id}/tables` with the `row_count` and `bytes` of the rows written.

**Tests:** `compliance/table-rows-archive.test.ts › restores each row with its values, refs and updated_at, and the tables' row counts and bytes`.

### `tables/restore-rows-event`

When `POST /restore` writes the rows of a table, the server MUST announce them in `rows.changed` events of at most 1000 rows each, each with a batch of its own.

**Reason:** a restored table reaches a device the way a written one does, in batches no larger than a write takes (`tables/rows-batch-limit`).

**Tests:** `compliance/table-rows-archive.test.ts › announces restored rows in rows.changed of at most 1000 rows`.

### `tables/restore-rows-unlogged`

When `POST /restore` writes the rows of a table, the server MUST NOT add a batch to the table's change log.

**Reason:** no one on the instance wrote the rows, so there is no write to take back. The batches a restore announces, and the table's `last_batch` after it, name no batch the log holds, and an undo of one answers `tables/undo-not-found`.

**Tests:** `compliance/table-rows-archive.test.ts › logs no batch for the rows a restore writes, so an undo of its last_batch answers batch_not_found`.

### `tables/restore-rows-undo`

When an undo names a batch that changed a row `POST /restore` wrote, the server MUST put the row back as the restore wrote it.

**Reason:** a restored row stands as no logged batch left it, so a later write over it is undone, and redone, as over any row.

**Tests:** `compliance/table-rows-archive.test.ts › undoes a write over restored rows, putting each back as the restore wrote it`.

### `tables/restore-rows-counts`

When `POST /restore` succeeds, the server MUST answer in `rows_imported` the number of rows it wrote, and in `rows_skipped` the number of rows of items it counted as duplicates or named in `links_taken`.

**Tests:** `compliance/table-rows-archive.test.ts › restores each row with its values, refs and updated_at, and the tables' row counts and bytes`, `› leaves the rows of an item counted as a duplicate as they are, counting the archive's in rows_skipped`.

### `tables/restore-rows-duplicate`

When `POST /restore` counts an item as a duplicate, the server MUST leave the rows the instance holds for it as they are and write none of the archive's.

**Reason:** a restore keeps the rows the instance holds for an item it counts as a duplicate (`archive/restore-duplicate-kept`).

**Tests:** `compliance/table-rows-archive.test.ts › leaves the rows of an item counted as a duplicate as they are, counting the archive's in rows_skipped`.

### `tables/restore-last-activity`

When `POST /restore` writes an item, the server MUST answer as its `last_activity_at` the `last_activity_at` the archive records.

**Reason:** a conversation restored keeps its place in a list by latest activity (`tables/last-activity-sort`), and a restored row is not new activity. An extension write moves `updated_at` past `last_activity_at` (`items/extension-last-activity`), so taking the later of the two would move an item up the list on a restore.

**Tests:** `compliance/table-rows-archive.test.ts › keeps an item's last_activity_at through a restore`, `compliance/table-rows-archive.test.ts › keeps the last_activity_at an extension write left behind updated_at`.

### `tables/restore-row-item`

If a line of `rows.ndjson.gz` names an `item_id` that no line of `items.ndjson.gz` holds, then the server MUST answer `400 validation_error` naming the line and `item_id`.

**Reason:** a row belongs to its item, and an archive carries the item with it.

**Tests:** `compliance/table-rows-archive.test.ts › refuses a row naming an item the archive does not hold, naming its line, and writes nothing`.

### `tables/restore-row-line`

If a line of `rows.ndjson.gz` is not a JSON object, then the server MUST answer `400 validation_error` naming the line.

**Reason:** a line that is not an object holds no field to name.

**Tests:** `compliance/table-rows-archive.test.ts › refuses a row line that is %s, naming its line, and writes nothing`.

### `tables/restore-row-shape`

If a line of `rows.ndjson.gz` is an object that holds no `table` that `tables/name-grammar` takes, no `id` that is a UUIDv7 in lowercase, no object of `values`, no `updated_at` that is an instant, in an archive at version 6 or later no `version` that is a whole number from 1 to 2^53 - 1, or, where it holds `refs`, anything but an array of distinct columns that each hold an item ID in `values`, then the server MUST answer `400 validation_error` naming the line and the field.

**Tests:** `compliance/table-rows-archive.test.ts › refuses a row line whose %s is malformed, naming its line and field, and writes nothing`, `› refuses a row line whose version is missing or is no whole number from 1, naming its line and field`.

### `tables/restore-row-limit`

If the `values` of a line of `rows.ndjson.gz`, written as JSON, are longer than 65536 bytes, then the server MUST answer `400 validation_error` naming the line and `values`.

**Reason:** no write leaves a row past `tables/rows-row-limit`.

**Tests:** `compliance/table-rows-archive.test.ts › refuses a row over 64 KiB, naming its line`.

### `tables/restore-rows-order`

If a line of `rows.ndjson.gz` does not come after the line before it in the order `tables/archive-rows-order` states, then the server MUST answer `400 validation_error` naming the line.

**Reason:** an export never writes repeated or out-of-order rows. This check does not detect a missing line; `archive/restore-line-counts` checks the counts.

**Tests:** `compliance/table-rows-archive.test.ts › refuses a row out of order or repeated, naming its line`.

### `tables/backup-rows-change`

The server MUST count a batch that changes rows as a change a backup holds.

**Reason:** a scheduled run skips a backup when nothing it holds has changed (`instance/backup-unchanged`), and rows change without their item.

**Tests:** `compliance/backups.test.ts › takes a scheduled backup after a batch changes rows, and skips one when nothing changed`.

## Searching rows

`GET /search` matches rows as well as items. A hit for a row is still an item: it answers the row's item under `item`, with its `metadata`, `relevance_score` and `snippet_html` as an item hit has them, and names the row under `row` as `{ "table", "id", "column" }`.

### `tables/search-row-hit`

When `GET /search` carries a `q` that a row's searchable columns match, the server MUST answer a hit for that row, apart from any hit for its item's own text.

**Reason:** a person searching for what a message said is looking for the message, so each row that matches is a hit of its own, as an item is.

**Tests:** `compliance/table-rows-search.test.ts › answers a row whose searchable column matches as a hit naming its item, table, row and column`.

### `tables/search-row-named`

The server MUST answer a row hit with the row's item under `item` and, under `row`, the row's table as `table`, its ID as `id` and as `column` the column its excerpt is drawn from.

**Tests:** `compliance/table-rows-search.test.ts › answers a row whose searchable column matches as a hit naming its item, table, row and column`.

### `tables/search-item-unnamed`

The server MUST NOT carry `row` on a hit for an item's own text.

**Tests:** `compliance/table-rows-search.test.ts › answers a row whose searchable column matches as a hit naming its item, table, row and column`.

### `tables/search-row-columns`

The server MUST match a row against the string values of the columns its table marks `searchable` `true`, and against no other column.

**Tests:** `compliance/table-rows-search.test.ts › matches a row by every word across its searchable columns, and never by a column not marked searchable or a value written as an item's id`.

### `tables/search-row-words`

The server MUST match a query against a row by the rules `search-and-filters/search-stem` to `search-and-filters/search-no-word` hold for an item, with the row's searchable columns in place of the item's text.

**Reason:** one query reads the same way against an item and against a row, so every word of it may match in any searchable column of the row.

**Tests:** `compliance/table-rows-search.test.ts › matches a row by every word across its searchable columns, and never by a column not marked searchable or a value written as an item's id`.

### `tables/search-row-reference`

The server MUST NOT match a value that a row holds as an item's ID, whatever the type of its column now is.

**Reason:** such a value is withheld from a key that may not read that item (`tables/rows-item-withheld`), and a column retyped from `item` to text keeps it so (`tables/rows-item-origin`).

**Tests:** `compliance/table-rows-search.test.ts › matches a row by every word across its searchable columns, and never by a column not marked searchable or a value written as an item's id`.

### `tables/search-row-reach`

The server MUST answer a row hit only to a credential that may read the row's item.

**Reason:** reading a row is reading its item (`tables/rows-read-access`).

**Tests:** `compliance/table-rows-search.test.ts › answers a row hit only where the search would answer its item: the key's reach, the search's narrowing and the bin`.

### `tables/search-row-narrowed`

When `GET /search` names a `type`, `state`, `source`, `tags`, `filter`, `include`, `occurred_after`, `occurred_before`, `updated_after` or `updated_before`, the server MUST answer a row hit only where the row's item meets it.

**Tests:** `compliance/table-rows-search.test.ts › answers a row hit only where the search would answer its item: the key's reach, the search's narrowing and the bin`.

### `tables/search-row-bin`

The server MUST NOT match a row of an item in the bin on `GET /search`, whatever `state` the search names.

**Tests:** `compliance/table-rows-search.test.ts › answers a row hit only where the search would answer its item: the key's reach, the search's narrowing and the bin`.

### `tables/search-row-rank`

When `GET /search` names no `sort`, or `sort=relevance`, the server MUST rank a row hit by BM25 over its table's searchable columns at equal weight, in one ranking with the item hits.

**Reason:** a row and an item that match a query are answered in the order of how well each matches, so a page never puts every item before every row.

**Tests:** `compliance/table-rows-search.test.ts › ranks row hits with item hits by BM25, scoring the best hit highest`.

### `tables/search-row-sort`

When `GET /search` names `sort=created_at`, `sort=updated_at`, `sort=occurred_at`, `sort=last_activity_at` or `sort=properties.<field>`, the server MUST order a row hit by its item's value.

**Reason:** a hit for a row is still an item, so it sorts where its item does.

**Tests:** `compliance/table-rows-search.test.ts › orders a sorted search's row hits by their item's value and breaks ties by item, own hit first, then table and row id`, `compliance/search-walk-writes.test.ts › orders a search by last_activity_at, which a row moves and updated_at does not`.

### `tables/search-row-ties`

When `GET /search` orders hits of one item that tie, the server MUST put the item's own hit first and its row hits after it, by table name and then row ID, ascending.

**Reason:** an unordered tie is two answers to one query (`search-and-filters/search-sort-ties`).

**Tests:** `compliance/table-rows-search.test.ts › orders a sorted search's row hits by their item's value and breaks ties by item, own hit first, then table and row id`.

### `tables/search-row-cursor`

When a client sends back the `next_cursor` of each page of a `GET /search` whose hits include rows with the same query while no item it may read and no row of one is written, the server MUST continue the ranking, so that walking to `null` delivers every item hit and every row hit once.

**Reason:** a write to a row changes the count of entries and tokens its table's hits are weighed by, so it moves their rank as a write to an item does (`search-and-filters/search-cursor`).

**Tests:** `compliance/table-rows-search.test.ts › walks a search whose hits include rows to a null cursor, delivering every hit once`.

### `tables/search-row-cursor-writes`

When a client walks a `GET /search` that names a `sort` other than `relevance` and whose hits include rows, by sending back the `next_cursor` of each page, and rows are written or deleted between the pages, the server MUST deliver once each row hit whose row exists throughout the walk.

**Reason:** a row hit sits after its item's own hit by table name and row ID (`tables/search-row-ties`), so a position names the row and a write before it moves nothing.

**Tests:** `compliance/search-walk-writes.test.ts › delivers each row that exists throughout once when rows are added and removed between pages`.

### `tables/search-row-depth`

The server MUST count each row hit as one of the 10,000 hits a search reads at most (`search-and-filters/search-depth`).

**Tests:** `compliance/table-rows-search.test.ts › counts row hits toward the depth of a search`.

### `tables/search-row-excerpt`

The server MUST draw a row hit's `snippet_html` from the searchable column with the most matched words in its excerpt, counting each word of a matched phrase, the first by name where two tie, by the rules `search-and-filters/excerpt-words` to `search-and-filters/excerpt-markup` hold for an item's excerpt.

**Tests:** `compliance/table-rows-search.test.ts › excerpts a row hit from its searchable column with the most matched words, marked and escaped`.

### `tables/search-row-written`

When a `put` or a `patch` changes a row's searchable values, the server MUST match the row by its new values, and not by its old ones, from that write's answer on.

**Tests:** `compliance/table-rows-search.test.ts › follows a row's put, patch and delete, an undo, and its item's purge`.

### `tables/search-row-deleted`

When a `delete` removes a row, the server MUST NOT match the row from that write's answer on.

**Tests:** `compliance/table-rows-search.test.ts › follows a row's put, patch and delete, an undo, and its item's purge`.

### `tables/search-row-undone`

When an undo puts a row back, changes it or removes it, the server MUST match the row as the undo left it from the undo's answer on.

**Tests:** `compliance/table-rows-search.test.ts › follows a row's put, patch and delete, an undo, and its item's purge`.

### `tables/search-row-purged`

When the server purges an item, the server MUST NOT match its rows from the purge's answer on.

**Tests:** `compliance/table-rows-search.test.ts › follows a row's put, patch and delete, an undo, and its item's purge`.

### `tables/search-row-restored`

When `POST /restore` writes rows, the server MUST match each by its table's searchable columns from the restore's answer on.

**Tests:** `compliance/table-rows-archive.test.ts › matches the rows a restore writes`, `compliance/table-own-restore.test.ts › finds the rows a restore writes to an item of core.table by the columns the item marks searchable`.

### `tables/search-column-withdrawn`

When a type change, or an update to the `columns` of an item of `core.table` or of a type below it, takes `searchable` from a column, changes its type to one other than `string`, `email` or `url`, removes it or removes its table, the server MUST NOT match a row by that column's values from the change's answer on.

**Reason:** a column a person has taken out of search is out of it at once, however many rows its table holds.

**Tests:** `compliance/table-rows-search.test.ts › follows a change to what a table marks searchable, a column removed, retyped within or away from text, and a table removed`, `› follows a change to the columns an item of core.table keeps`, `› rebuilds a large table's index through table-row-cleanup, matching nothing by a withdrawn column meanwhile`.

### `tables/search-column-retyped-text`

When a type change, or an update to the `columns` of an item of `core.table` or of a type below it, changes a column's type between `string`, `email` and `url` and leaves it `searchable` `true`, the server MUST go on matching the rows of the tables it applies to by that column's values.

**Reason:** the values are text under each of those types, so the column stays in search as its type still says.

**Tests:** `compliance/table-rows-search.test.ts › follows a change to what a table marks searchable, a column removed, retyped within or away from text, and a table removed`, `› follows a change to the columns an item of core.table keeps`.

### `tables/search-column-added`

When a type change, or an update to the `columns` of an item of `core.table` or of a type below it, marks a column `searchable` `true`, the server MUST match the rows of the tables it applies to by that column at the latest once `table-row-cleanup` has run.

**Reason:** a type change rebuilds at most 1,000 rows inline and leaves the remaining tables to paged background work, so other writes do not wait for all affected rows.

**Tests:** `compliance/table-rows-search.test.ts › follows a change to what a table marks searchable, a column removed, retyped within or away from text, and a table removed`, `› follows a change to the columns an item of core.table keeps`, `› rebuilds a large table's index through table-row-cleanup, matching nothing by a withdrawn column meanwhile`.

### `tables/search-rebuilding`

While `table-row-cleanup` has still to rebuild the index of a table after a change to its columns, the server MUST NOT answer a row hit from that table.

**Reason:** until the rebuild ends, the index holds some rows by the old columns and some by the new, and neither answer is what the columns now say.

**Tests:** `compliance/table-rows-search.test.ts › rebuilds a large table's index through table-row-cleanup, matching nothing by a withdrawn column meanwhile`.

### `tables/mcp-find-row`

When `marfa_find` answers a search hit for a row, the server MUST name the row in the entry's `row`, as `GET /search` names it.

**Tests:** `compliance/table-rows-search.test.ts › names the row of a row hit in marfa_find`.

## Linking to a row

A link names a row by `#^` and the row's ID after the item's name, `[[item#^row]]`, as Obsidian names a block. It stays a link to the item, and the row is the one with that ID among the item's tables: a row ID is unique within its table, so where two tables of one item hold the same ID, the link names both. The device's half is `device/link-parts-row` and `device/body-link-row`.
