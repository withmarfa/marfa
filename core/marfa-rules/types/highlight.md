**Use for**

- A passage highlighted in something you keep.

**Not for**

- The source itself. Writing of your own is a `core.note`. A web address to come back to is a `core.bookmark`.

**Body**

- `text` is the passage and is required. `note` is what you add about it.
- On a web page, also set `exact`, `prefix` and `suffix` from the page's plain text, so an app can find the passage again after the page changes. Set `start_location` and `end_location`, with `locator_type` `offset`, as a hint to where it was.

**Edges**

- `excerpt-of` runs from this highlight to the item the passage came from. A highlight has one source.
