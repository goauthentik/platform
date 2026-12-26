use std::{collections::HashMap, sync::Arc};

use authentik_client::apis::configuration::Configuration;
use reqwest::header::{HeaderMap, HeaderName, HeaderValue};
use reqwest_cookie_store::CookieStoreMutex;

use crate::executor::{FlowError, FlowExecutor, HEADER_AUTHENTIK_REMOTE_IP, Solver};

#[derive(Default)]
pub struct FlowExecutorBuilder {
    flow_slug: Option<String>,
    ref_config: Option<Configuration>,
    solvers: Vec<Box<dyn Solver + Send + Sync>>,
    pub(crate) answers: HashMap<String, String>,
    pub(crate) headers: HeaderMap,
    jar: Option<Arc<CookieStoreMutex>>,

    pending_err: Option<FlowError>,
}

impl FlowExecutorBuilder {
    #[must_use]
    #[expect(
        clippy::needless_pass_by_value,
        reason = "public builder API accepts any owned ToString"
    )]
    pub fn flow<T: ToString>(mut self, slug: T) -> Self {
        self.flow_slug = Some(slug.to_string());
        self
    }

    #[must_use]
    #[expect(
        clippy::needless_pass_by_value,
        reason = "public builder API accepts any owned ToString"
    )]
    pub fn base_url<T: ToString>(mut self, url: T) -> Self {
        self.ref_config = Some(Configuration {
            base_path: url.to_string(),
            ..Default::default()
        });
        self
    }

    #[must_use]
    pub fn reference_config(mut self, config: Configuration) -> Self {
        self.ref_config = Some(config);
        self
    }

    #[must_use]
    #[expect(
        clippy::needless_pass_by_value,
        reason = "public builder API accepts any owned ToString"
    )]
    pub fn with_answer<T: ToString>(mut self, component: T, answer: T) -> Self {
        self.answers
            .insert(component.to_string(), answer.to_string());
        self
    }

    #[must_use]
    pub fn with_solver<S: Solver + Send + Sync + 'static>(mut self, solver: S) -> Self {
        self.solvers.push(Box::new(solver));
        self
    }

    /// Share cookies with another executor, e.g. to run a flow in the session
    /// another executor authenticated.
    #[must_use]
    pub fn cookie_jar(mut self, jar: Arc<CookieStoreMutex>) -> Self {
        self.jar = Some(jar);
        self
    }

    #[must_use]
    pub fn with_delegated_client_ip(mut self, ip: &str) -> Self {
        let value = match HeaderValue::from_str(ip).map_err(|e| FlowError::Other(eyre::eyre!(e))) {
            Ok(v) => v,
            Err(e) => {
                self.pending_err = Some(e);
                return self;
            }
        };
        self.headers
            .insert(HeaderName::from_static(HEADER_AUTHENTIK_REMOTE_IP), value);
        self
    }

    #[expect(
        clippy::unused_async,
        clippy::unused_async_trait_impl,
        reason = "public async API awaited by callers in other crates"
    )]
    pub async fn build(self) -> Result<FlowExecutor, FlowError> {
        if let Some(err) = self.pending_err {
            return Err(err);
        }
        let Some(flow_slug) = self.flow_slug else {
            return Err(FlowError::Other(eyre::eyre!("Missing flow slug")));
        };
        let Some(ref_config) = self.ref_config else {
            return Err(FlowError::Other(eyre::eyre!("Missing reference config")));
        };
        let mut fe = FlowExecutor::new(flow_slug, ref_config, self.headers, self.jar)?;
        fe.answers = self.answers;
        if !self.solvers.is_empty() {
            fe.solvers = self.solvers;
        }
        Ok(fe)
    }
}
