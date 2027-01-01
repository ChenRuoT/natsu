//! File destinations are parsed once, before GPUI dispatch. No selected project
//! participates in resolution, including when a menu stays open across a switch.
use super::{normalize_tool_path, parse_location};
use natsu_core::{
    files::{self, document},
    i18n::tr,
    remote::parse_remote_path,
};
use std::path::Path;

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Target {
    pub path: String,
    expected: Option<natsu_core::git::inventory::Observation>,
    pub base: Option<String>,
    pub location: Option<(usize, usize)>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct FileLink {
    pub choices: Vec<Target>,
    pub confirm: bool,
}

impl FileLink {
    pub(crate) fn payload_bytes(&self) -> usize {
        size_of::<Self>()
            + self.choices.capacity() * size_of::<Target>()
            + self
                .choices
                .iter()
                .map(|t| {
                    t.path.capacity()
                        + t.base.as_ref().map_or(0, String::capacity)
                        + t.expected.as_ref().map_or(0, |o| {
                            o.id.host.capacity()
                                + o.id.repository.capacity()
                                + o.id.checkout.capacity()
                                + o.head.capacity()
                                + o.path.capacity()
                                + o.branch.as_ref().map_or(0, String::capacity)
                        })
                })
                .sum::<usize>()
    }

    pub fn label(&self) -> String {
        self.choices
            .iter()
            .map(|t| t.path.as_str())
            .collect::<Vec<_>>()
            .join("\n")
    }

    pub fn single(&self) -> Option<&Target> {
        match self.choices.as_slice() {
            [only] if !self.confirm => Some(only),
            _ => None,
        }
    }

    pub fn prompt(
        &self,
        window: &mut gpui::Window,
        cx: &mut gpui::App,
    ) -> impl Future<Output = Option<Target>> + use<> {
        let mut buttons = self
            .choices
            .iter()
            .enumerate()
            .map(|(i, _)| {
                if self.choices.len() == 1 {
                    gpui::PromptButton::new(tr("Open in Natsu"))
                } else {
                    gpui::PromptButton::new((i + 1).to_string())
                }
            })
            .collect::<Vec<_>>();
        buttons.push(gpui::PromptButton::cancel(tr("Cancel")));
        let detail = self
            .choices
            .iter()
            .enumerate()
            .map(|(i, t)| format!("{}. {}", i + 1, t.path))
            .collect::<Vec<_>>()
            .join("\n");
        let title = if self.choices.is_empty() {
            tr("The file’s original directory is unknown.")
        } else if self.confirm && self.choices.len() == 1 {
            tr("The original directory was not recorded. Open this path?")
        } else {
            tr("Choose the file to open")
        };
        let answer = window.prompt(
            gpui::PromptLevel::Warning,
            title,
            Some(&detail),
            &buttons,
            cx,
        );
        let choices = self.choices.clone();
        async move { choices.get(answer.await.ok()?).cloned() }
    }
}

impl From<Target> for FileLink {
    fn from(target: Target) -> Self {
        Self {
            choices: vec![target],
            confirm: false,
        }
    }
}

fn drive(path: &str) -> bool {
    let b = path.as_bytes();
    b.first().is_some_and(u8::is_ascii_alphabetic) && b.get(1) == Some(&b':')
}

fn absolute(path: &str) -> bool {
    Path::new(path).has_root()
        || path.starts_with('/')
        || path.starts_with("\\\\")
        || (drive(path) && matches!(path.as_bytes().get(2), Some(b'/' | b'\\')))
}

pub(super) fn resolve(path: &str, base: &str) -> String {
    // A Windows path on another platform must not become a relative POSIX path.
    if !cfg!(windows) && drive(path) && parse_remote_path(base).is_none() {
        return path.to_owned();
    }
    document::resolve_path(Path::new(path), Path::new(base))
        .to_string_lossy()
        .into_owned()
}

/// A document has a single base. For a reply, exact tool targets take
/// precedence over less specific evidence from other operations in the turn.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct FileContext {
    pub root: String,
    pub legacy: bool,
    pub dirs: Vec<String>,
    pub checkouts: Vec<natsu_core::git::inventory::Observation>,
    // Current assignments are suggestions for unbound history, never operation evidence.
    pub candidates: Vec<String>,
    pub tool_roots: Vec<(String, String)>,
    files: Vec<(Target, bool)>,
}

impl FileContext {
    pub fn new(root: &str) -> Self {
        Self {
            root: root.into(),
            ..Default::default()
        }
    }

    pub fn for_tool(&self, id: &str) -> Self {
        let mut result = self.clone();
        for (tool, dir) in &self.tool_roots {
            if tool == id && !result.dirs.contains(dir) {
                result.dirs.push(dir.clone());
                result.legacy = false;
            }
        }
        result
    }

    pub fn operation(&self, dirs: &[String]) -> Self {
        let mut result = Self::new(&self.root);
        result.legacy = self.legacy;
        result.checkouts.clone_from(&self.checkouts);
        if dirs.is_empty() {
            result.dirs.clone_from(&self.dirs);
            result.candidates.clone_from(&self.candidates);
            return result;
        }
        let mut independent = true;
        for dir in dirs {
            let dir = normalize_tool_path(dir);
            if dir.contains("://") || (drive(&dir) && !absolute(&dir)) {
                continue;
            }
            independent &= absolute(&dir);
            let dir = resolve(&dir, &self.root);
            if !result.dirs.contains(&dir) {
                result.dirs.push(dir);
            }
        }
        if result.dirs.is_empty() {
            result.legacy = true;
        } else if independent {
            result.legacy = false;
        }
        result
    }

    pub fn record(&mut self, op: &Self, path: Option<&str>) {
        if !op.legacy && !op.dirs.is_empty() {
            self.legacy = false;
        }
        for dir in &op.dirs {
            if !self.dirs.contains(dir) {
                self.dirs.push(dir.clone());
            }
        }
        if let Some(path) = path {
            let link = op.link(path, None);
            self.files
                .extend(link.choices.into_iter().map(|t| (t, link.confirm)));
        }
    }

    pub fn link(&self, raw: &str, fallback: Option<(usize, usize)>) -> FileLink {
        if drive(raw) && !absolute(raw) {
            return FileLink::default();
        }
        let (path, location) = parse_location(raw);
        let location = location.or(fallback);
        if path.is_empty() || path.contains("://") || (drive(&path) && !absolute(&path)) {
            return FileLink::default();
        }
        let direct = absolute(&path) || path.starts_with("~/");
        let mut link = FileLink {
            confirm: !direct && self.legacy,
            ..Default::default()
        };
        let mut add = |path: String, base: Option<String>| {
            if (absolute(&path) || parse_remote_path(&path).is_some())
                && !link
                    .choices
                    .iter()
                    .any(|t| files::path_key(&t.path) == files::path_key(&path))
            {
                let expected =
                    natsu_core::git::inventory::checkout_at(&self.checkouts, &path).cloned();
                link.choices.push(Target {
                    expected,
                    path,
                    base,
                    location,
                });
            }
        };
        if direct {
            let path = resolve(&path, &self.root);
            let base = self
                .dirs
                .iter()
                .chain(&self.candidates)
                .chain([&self.root])
                .chain(self.checkouts.iter().map(|c| &c.path))
                .filter(|b| !b.is_empty() && files::is_equal_or_inside(&path, b))
                .max_by_key(|b| b.len())
                .cloned();
            add(path, base);
        } else {
            let mut matched = false;
            let mut confirm = false;
            for (target, uncertain) in &self.files {
                if Path::new(&target.path).ends_with(&path) {
                    add(target.path.clone(), target.base.clone());
                    matched = true;
                    confirm |= uncertain;
                }
            }
            if matched {
                link.confirm = confirm;
            } else {
                let dirs = if self.dirs.is_empty() && self.legacy && !self.candidates.is_empty() {
                    &self.candidates[..]
                } else if self.dirs.is_empty() {
                    std::slice::from_ref(&self.root)
                } else {
                    &self.dirs[..]
                };
                for dir in dirs {
                    add(resolve(&path, dir), Some(dir.clone()));
                }
            }
        }
        link
    }
}

impl Target {
    pub(crate) fn verify(&self) -> Result<(), String> {
        if let Some(expected) = &self.expected
            && natsu_core::git::inventory::Inventory::read(Path::new(&expected.path))
                .ok()
                .and_then(|i| i.at(&self.path).map(|c| c.id.clone()))
                .as_ref()
                != Some(&expected.id)
        {
            return Err(natsu_core::i18n::tr_fmt(
                "Could not open {path}",
                &[("path", &self.path)],
            ));
        }
        Ok(())
    }
    /// Run off the UI thread. A linked checkout uses a .git file instead of a directory.
    /// Never substitute a sibling checkout for a path that has disappeared.
    pub fn checkout(self) -> Result<(String, String), String> {
        if parse_remote_path(&self.path).is_some() {
            return Ok((
                self.base.unwrap_or_else(|| files::parent_path(&self.path)),
                self.path,
            ));
        }
        self.verify()?;
        let path = Path::new(&self.path);
        if !path.is_absolute() || !path.is_file() {
            return Err(natsu_core::i18n::tr_fmt(
                "Could not open {path}",
                &[("path", &self.path)],
            ));
        }
        let parent = path.parent().ok_or_else(|| self.path.clone())?;
        let root = parent
            .ancestors()
            .find(|dir| dir.join(".git").exists())
            .or_else(|| {
                self.base
                    .as_deref()
                    .map(Path::new)
                    .filter(|dir| path.starts_with(dir))
            })
            .unwrap_or(parent);
        Ok((root.to_string_lossy().into_owned(), self.path))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn file_provenance_handles_locations_without_reparsing() {
        let context = FileContext::new(if cfg!(windows) { "D:/a" } else { "/a" });
        for raw in [
            r"E:\b\lib.rs:12:3",
            "/E:/b/lib.rs:12:3",
            "file:///E:/b/lib.rs:12:3",
            "file:///E:/b/lib.rs#L12C3",
            "file://localhost/E:/b/lib.rs:12:3",
        ] {
            let link = context.link(raw, None);
            let file = link.single().unwrap();
            assert_eq!(file.path.replace('\\', "/"), "E:/b/lib.rs");
            assert_eq!(file.location, Some((12, 3)));
        }
        let url = context.link("file:///E:/b/100%2520%23L7#L2", None);
        let file = url.single().unwrap();
        assert_eq!(file.path.replace('\\', "/"), "E:/b/100%20#L7");
        assert_eq!(file.location, Some((2, 1)));
        let literal = context.link("natsu-literal-file:100%20#L7", None);
        let file = literal.single().unwrap();
        assert!(file.path.ends_with("100%20#L7"));
        assert_eq!(file.location, None);
        assert!(context.link("E:relative.rs", None).choices.is_empty());
        assert!(
            FileContext::default()
                .link("missing.rs", None)
                .choices
                .is_empty()
        );
    }

    #[test]
    fn file_provenance_tool_without_cwd_and_nested_checkout() {
        let mut ctx = FileContext::new("/home");
        ctx.legacy = true;
        ctx.candidates = vec!["/new".into(), "/new/inner".into()];
        let unbound = ctx.operation(&[]).link("same.rs", None);
        assert!(unbound.confirm);
        assert_eq!(unbound.choices.len(), 2);
        assert_eq!(
            ctx.link("/new/inner/a.rs", None)
                .single()
                .unwrap()
                .base
                .as_deref(),
            Some("/new/inner")
        );
        ctx.tool_roots.push(("read".into(), "/old".into()));
        let op = ctx.for_tool("read").operation(&[]);
        ctx.record(&op, Some("src/same.rs"));
        let link = ctx.link("same.rs", None);
        assert_eq!(
            link.single().unwrap().path.replace('\\', "/"),
            "/old/src/same.rs"
        );
        assert_eq!(
            ctx.operation(&[])
                .link("file.rs", None)
                .single()
                .unwrap()
                .path
                .replace('\\', "/"),
            "/old/file.rs"
        );
    }

    #[test]
    fn file_provenance_keeps_host_and_conflicting_candidates() {
        let a = FileContext::new("remote://host/a");
        let b = a.operation(&["/b".into()]);
        assert_eq!(
            b.link("src/test.rs", None).single().unwrap().path,
            "remote://host/b/src/test.rs"
        );
        assert_eq!(
            b.link("file:///c/src/test.rs", None).single().unwrap().path,
            "remote://host/c/src/test.rs"
        );
        let mut reply = a.clone();
        reply.record(&a, Some("src/test.rs"));
        reply.record(&b, Some("src/test.rs"));
        let link = reply.link("src/test.rs:3:7", None);
        assert!(link.single().is_none());
        assert_eq!(link.choices.len(), 2);
        assert!(link.choices.iter().all(|t| t.location == Some((3, 7))));
        assert_eq!(
            reply.link("/a/src/test.rs", None).single().unwrap().path,
            "remote://host/a/src/test.rs"
        );
        let mut legacy = a;
        legacy.legacy = true;
        assert!(legacy.link("src/test.rs", None).confirm);
        assert!(
            legacy
                .operation(&["/b".into()])
                .link("src/test.rs", None)
                .single()
                .is_some()
        );
    }
}
