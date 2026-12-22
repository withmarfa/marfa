//! RFC 6901 JSON pointers, the form of every `path` in a refusal's `details.errors`.

/// One reference token: `~` as `~0` and `/` as `~1`.
pub fn token(step: impl std::fmt::Display) -> String {
    step.to_string().replace('~', "~0").replace('/', "~1")
}

/// The pointer to the member or element each step names, from the root.
pub fn pointer<S: AsRef<str>>(steps: impl IntoIterator<Item = S>) -> String {
    steps
        .into_iter()
        .map(|step| format!("/{}", token(step.as_ref())))
        .collect()
}

/// `parent` with one more step.
pub fn child(parent: &str, step: impl std::fmt::Display) -> String {
    format!("{parent}/{}", token(step))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_pointer_escapes_tilde_before_slash() {
        assert_eq!(
            pointer(["properties", "a/b~c", "1"]),
            "/properties/a~1b~0c/1"
        );
        assert_eq!(pointer(["~1"]), "/~01");
        assert_eq!(pointer(["properties", ""]), "/properties/");
        assert_eq!(pointer(Vec::<String>::new()), "");
    }
}
