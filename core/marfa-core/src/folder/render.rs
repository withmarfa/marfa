use super::{
    Catalog, CoreError, EdgeTypes, Folder, HashSet, ID_FIELD, Item, Names, Path, Result, Settings,
    VERSION_FIELD, Value, carries_frontmatter, document, executable, fields, form, state,
};

impl Folder {
    pub(super) fn keeps_permissions(&self) -> bool {
        *self
            .permissions
            .get_or_init(|| executable::kept(&self.state_dir))
    }

    pub(super) fn members(&self, settings: &Settings) -> Result<HashSet<String>> {
        Ok(self
            .core
            .held_by(&*self.holds_by(settings)?)?
            .into_iter()
            .map(|item| item.id)
            .collect())
    }

    pub(super) fn render(
        &self,
        item: &Item,
        path: &str,
        line: Option<i64>,
        catalog: &Catalog,
        edge_types: &EdgeTypes,
        lines: LinesBy<'_>,
    ) -> Result<Rendered> {
        #[cfg(test)]
        super::test_support::RENDERED.with(|rendered| rendered.set(rendered.get() + 1));
        #[cfg(test)]
        super::test_support::RENDERED_ITEMS
            .with(|rendered| rendered.borrow_mut().insert(item.id.clone()));
        #[cfg(debug_assertions)]
        crate::fault::hold(|| "folder-render");
        let rendered = self.render_with(item, path, line, catalog, edge_types, lines)?;
        let (names, typed, bound) = lines;
        if typed.is_none()
            && carries_frontmatter(Path::new(path))
            && let Ok(text) = &rendered.text
            && let Some(form) = self.placement(&item.id)?.and_then(|edge| {
                edge.properties
                    .get(form::FORM_PROPERTY)
                    .and_then(form::Form::read)
            })
            && let Some(stand_in) = form.stand_in(&document::read(text).front, &item.occurred_at)
        {
            let shaped = self.render_with(
                item,
                path,
                line,
                catalog,
                edge_types,
                (names, Some(&stand_in), bound),
            )?;
            if shaped.text.is_ok() {
                return Ok(shaped);
            }
        }
        Ok(rendered)
    }

    fn render_with(
        &self,
        item: &Item,
        path: &str,
        line: Option<i64>,
        catalog: &Catalog,
        edge_types: &EdgeTypes,
        lines: LinesBy<'_>,
    ) -> Result<Rendered> {
        let body_field = fields::body_field(catalog, &item.r#type);
        let body = item
            .properties
            .get(body_field)
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string();
        let (names, typed, bound) = lines;
        let links = super::lines::body_links(&*self.core.conn()?, item, &body, catalog, names)?;
        if !carries_frontmatter(Path::new(path)) {
            return Ok(Rendered {
                text: Ok(body),
                removed: super::lines::links_removed(&*self.core.conn()?, bound, &links)?,
                links,
                embeds: Vec::new(),
                unanswered: Vec::new(),
                lines: Vec::new(),
            });
        }
        let found = super::embeds::shown_in(&*self.core.conn()?, item, path, &body, catalog)?;
        let unanswered = found
            .iter()
            .filter(|embed| embed.item.is_none())
            .filter_map(|embed| embed.named.clone())
            .collect();
        let embeds = items_of(item, found);
        let mut shown = links.clone();
        shown.extend(embeds.iter().filter(|id| !links.contains(id)).cloned());
        let removed = super::lines::links_removed(&*self.core.conn()?, bound, &shown)?;
        shown.extend(removed.iter().cloned());
        let mut outside = embeds.clone();
        if !outside.is_empty() {
            let settings = self.settings()?;
            let holds = self.holds_by(&settings)?;
            let held = crate::folder_settings::held_among(&*self.core.conn()?, &holds, &outside)?;
            outside.retain(|id| !held.contains(id));
        }
        let mut front = fields::lines_of(item, typed.map(|document| &document.front))?;
        match typed.and_then(|document| document.front.get(fields::OCCURRED_AT_FIELD)) {
            Some(Value::Null) if !front.contains_key(fields::OCCURRED_AT_FIELD) => {
                front.insert(fields::OCCURRED_AT_FIELD.into(), Value::Null);
            }
            Some(_) => {
                front.insert(
                    fields::OCCURRED_AT_FIELD.into(),
                    Value::String(item.occurred_at.clone()),
                );
            }
            None => {}
        }
        for (field, value) in &item.properties {
            if field != body_field && !fields::reserved(field, edge_types) {
                front.insert(field.clone(), value.clone());
            }
        }
        let (entries, written) = self.lines_for(
            item,
            edge_types,
            catalog,
            names,
            typed.map(|document| &document.front),
            (&shown, &outside),
            bound.map_or(&[][..], |bound| &bound.lines),
        )?;
        front.extend(entries);
        front.insert(ID_FIELD.into(), Value::String(item.id.clone()));
        if let Some(line) = line {
            front.insert(VERSION_FIELD.into(), Value::from(line));
        }
        if let Some(typed) = typed {
            fields::keep_empty_properties(&mut front, &typed.front, edge_types, body_field);
            fields::keep_equivalent(&mut front, &typed.front, edge_types);
        }
        Ok(Rendered {
            text: if crate::fault::named("render-frontmatter").as_deref() == Some(path) {
                Err(CoreError::Invalid(
                    "cannot preserve this frontmatter: injected rendering failure".into(),
                ))
            } else {
                document::write(&front, &body, typed)
            },
            links,
            removed,
            embeds,
            unanswered,
            lines: written,
        })
    }
}

type LinesBy<'a> = (
    &'a Names,
    Option<&'a document::Document>,
    Option<&'a state::Bound>,
);

pub(super) struct Rendered {
    pub(super) text: Result<String>,
    pub(super) links: Vec<String>,
    // The links taken out of the file whose edges stay (`folder-documents/edges-flag-link-removed`).
    pub(super) removed: Vec<String>,
    pub(super) embeds: Vec<String>,
    // The embeds that name no item the copy joins to this one.
    pub(super) unanswered: Vec<state::Awaited>,
    pub(super) lines: Vec<state::Line>,
}

pub(super) fn embedded_items(
    conn: &rusqlite::Connection,
    item: &Item,
    path: &str,
    body: &str,
    catalog: &Catalog,
) -> Result<Vec<String>> {
    let shown = super::embeds::shown_in(conn, item, path, body, catalog)?;
    Ok(items_of(item, shown))
}

fn items_of(item: &Item, shown: Vec<super::embeds::Shown>) -> Vec<String> {
    let mut embeds: Vec<String> = Vec::new();
    for id in shown.into_iter().filter_map(|shown| shown.item) {
        if id != item.id && !embeds.contains(&id) {
            embeds.push(id);
        }
    }
    embeds
}
