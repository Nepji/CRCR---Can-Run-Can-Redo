//! The answer of `--plan` (ADR 3.4).

use super::*;
use crate::cli::out::Out;
use crate::error::Args;
use crate::names::show;
use crate::texts::{self, Lang, text};
use serde_json::{Value, json};

impl Plan {
    /// JSON has the warnings only inside the plan.
    pub fn show(&self, out: &mut Out) {
        out.event("plan", self.json());
        if out.json() {
            return;
        }
        for line in self.text(texts::lang()) {
            out.plain(&line);
        }
        for warning in &self.warnings {
            out.warning(warning);
        }
    }

    fn text(&self, lang: Lang) -> Vec<String> {
        let word = |code: &str| text(lang, code, &vec![]);
        let path = |path: &Path| show(path.as_os_str().as_bytes());
        let full =
            |folder: &Path| -> PathBuf { self.root.path.join(folder).components().collect() };
        let viewer = self.request.viewer;
        let mut lines = vec![("label_file", path(self.request.program()))];
        if !viewer {
            lines.push(("label_sandbox", path(&self.root.path)));
            lines.push(("label_folder", path(&full(&self.unit.folder))));
        }
        for active in &self.unit.limits {
            let limit = word(match active.limit {
                Limit::NoNet => "limit_no_net",
                Limit::NoShare => "limit_no_share",
            });
            let mut args: Args = vec![("folder", encode_path(&full(&active.from)))];
            let from = match &active.via {
                _ if viewer => None,
                None => Some("limit_from"),
                Some(tag) => {
                    args.push(("tag", tag.clone()));
                    Some("limit_via")
                }
            };
            let from = from.map(|code| format!(", {}", text(lang, code, &args)));
            lines.push(("label_limits", limit + &from.unwrap_or_default()));
        }
        if self.unit.limits.is_empty() {
            lines.push(("label_limits", word("label_none")));
        }
        let access = self.access().map(|access| {
            let mode = word(if access.mode == "rw" {
                "mode_rw"
            } else {
                "mode_ro"
            });
            let plain = |text: &str| show(&decode(text).unwrap_or_default());
            format!("{}, {mode}, {}", plain(&access.path), plain(&access.inside))
        });
        lines.push(("label_access", access.unwrap_or_else(|| word("label_none"))));
        let engine = engine_name(&self.engine.engine);
        lines.push(("label_engine", show(engine.as_bytes())));
        let once = self.request.once || viewer;
        lines.push((
            "label_mode",
            word(if once { "mode_once" } else { "mode_lasting" }),
        ));
        let line = |(label, value): (&str, String)| format!("{}: {value}", word(label));
        lines.into_iter().map(line).collect()
    }

    /// What `--expect` of a later `run` is compared with: all that is shown, and the unit's id.
    pub(crate) fn expect(&self) -> String {
        let mut shown = self.shown();
        shown["id"] = self.unit.id.as_str().into();
        shown.to_string()
    }

    fn json(&self) -> Value {
        let warning = |warning: &Warning| {
            let args = warning.args.iter();
            let args = args.map(|(name, value)| (name.to_string(), Value::from(value.as_str())));
            json!({ "code": warning.code, "args": Value::Object(args.collect()) })
        };
        let mut plan = self.shown();
        plan["warnings"] = self.warnings.iter().map(warning).collect();
        plan["expect"] = (!self.request.viewer).then(|| self.expect()).into();
        plan
    }

    fn shown(&self) -> Value {
        let sandbox = |path: &Path| (!self.request.viewer).then(|| encode_path(path));
        let limit = |active: &Active| {
            let name = match active.limit {
                Limit::NoNet => "no-net",
                Limit::NoShare => "no-share",
            };
            json!({ "name": name, "from": encode_path(&active.from), "via": active.via })
        };
        let access = |access: Access| json!({ "path": access.path, "mode": access.mode, "inside": access.inside });
        json!({
            "file": encode_path(self.request.program()),
            "root": sandbox(&self.root.path),
            "unit": sandbox(&self.unit.folder),
            "engine": engine_name(&self.engine.engine),
            "once": self.request.once || self.request.viewer,
            "limits": self.unit.limits.iter().map(limit).collect::<Vec<_>>(),
            "access": self.access().map(access),
        })
    }
}

#[cfg(test)]
mod tests;
