//! The environment the runtime boundary probe sets, and what each guest may see of it.
//!
//! The host suite sets both variables before it starts the runtime. The
//! probe guest, standing in for the engine guest, holds [`ENGINE_VAR`] and not
//! [`HOST_VAR`]. The adapter it loads holds neither.

/// The reference of the source adapter the probe loads and runs.
pub const ADAPTER: &str = "probe:env@0.1.0";

/// The answer the adapter's one model turn is scripted to give.
pub const MODEL_ANSWER: &str = "checked";

/// An `EMERY_*` variable the runtime inherits for the engine guest alone.
pub const ENGINE_VAR: Variable = Variable {
    name: "EMERY_PROBE_ENV",
    value: "emery-env-sentinel",
};

/// A host variable the runtime inherits for no guest.
pub const HOST_VAR: Variable = Variable {
    name: "PROBE_HOST_SECRET",
    value: "emery-host-sentinel",
};

/// A host environment variable the suite sets, by name and value.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Variable {
    /// The variable's name.
    pub name: &'static str,
    /// The sentinel value it carries.
    pub value: &'static str,
}

impl Variable {
    /// Returns whether `env` holds this variable with its value.
    #[must_use]
    pub fn is_set_in(self, env: &[(String, String)]) -> bool {
        env.iter().any(|(name, value)| name == self.name && value == self.value)
    }

    /// Returns whether any entry of `env` carries this variable's name or value.
    #[must_use]
    pub fn reaches(self, env: &[(String, String)]) -> bool {
        env.iter().any(|(name, value)| name == self.name || value.contains(self.value))
    }
}
