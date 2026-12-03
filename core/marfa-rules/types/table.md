**Use for**

- A table you keep by hand, with the columns you choose. Its rows are written to the item's `table` table, not as items.

**Not for**

- Things you open and link on their own, such as notes or tasks. Each is its own item.

**Row order**

- `order` names one of your columns, of type `string`, `number`, `integer` or `datetime`, and rows read in its order. With no `order`, they read in the order they were made.
- To keep an order a person drags, use a `string` column of fractional sort keys and name it in `order`, so a move rewrites one row. Keys compare by code point.
- A row number you show is a position. Do not store it.
