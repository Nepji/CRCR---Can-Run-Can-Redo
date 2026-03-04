/// Values for the places of a text. Path places (`names::PATH_PLACES`) hold `%XX` form.
pub type Args = Vec<(&'static str, String)>;
#[derive(Debug, Clone, PartialEq)]
pub struct Error {
    pub code: &'static str,
    pub args: Args,
    pub kind: Kind,
    pub detail: Option<String>,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Usage,
    Refused,
    System,
    Failed,
}
#[derive(Debug, Clone, PartialEq)]
pub struct Warning {
    pub code: &'static str,
    pub args: Args,
}
pub type Result<T> = std::result::Result<T, Error>;
impl Error {
    pub fn new(kind: Kind, code: &'static str, args: Args) -> Self {
        debug_assert!(crate::texts::known(code).is_some(), "{code}");
        Error {
            code,
            args,
            kind,
            detail: None,
        }
    }
    /// Adds the technical cause.
    pub fn because(self, cause: impl ToString) -> Self {
        Error {
            detail: Some(cause.to_string()),
            ..self
        }
    }
    /// Code `not_built`, kind `Failed`: the body of every stub.
    pub fn not_built() -> Self {
        Error::new(Kind::Failed, "not_built", vec![])
    }
    /// 2, 3, 4, 5 by kind; 125 for all of them if `launch` (`run`, `open`, `--plan` included).
    pub fn exit(&self, launch: bool) -> u8 {
        if launch {
            return 125;
        }
        match self.kind {
            Kind::Usage => 2,
            Kind::Refused => 3,
            Kind::System => 4,
            Kind::Failed => 5,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn exit_codes() {
        for (kind, code) in [
            (Kind::Usage, 2),
            (Kind::Refused, 3),
            (Kind::System, 4),
            (Kind::Failed, 5),
        ] {
            let error = Error::new(kind, "not_built", vec![]);
            assert_eq!(error.exit(false), code);
            assert_eq!(error.exit(true), 125);
        }
    }

    #[test]
    fn not_built_and_because() {
        let error = Error::not_built();
        assert_eq!(error.code, "not_built");
        assert_eq!((error.exit(false), error.exit(true)), (5, 125));
        assert_eq!(error.detail, None);
        assert_eq!(error.because("x").detail.as_deref(), Some("x"));
    }
}
