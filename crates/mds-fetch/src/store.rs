//! The optional response store of a native host.

use std::fmt::Debug;

use mds::{envelope_keeps_header, CacheRule, MdsError, NetworkPolicy, Request, Response};

/// The host store for responses of requests with a cache rule.
pub trait ResponseStore: Send + Sync + Debug {
    /// Give a fresh response for this request, or `None` on a miss.
    ///
    /// # Errors
    ///
    /// A cache read refusal. This error stops the compile.
    fn lookup(&self, request: &Request) -> Result<Option<Response>, MdsError>;

    /// Store an eligible response after the compile succeeds. The host collects its
    /// own store failures; they do not fail the compile.
    fn store(&self, request: &Request, response: &Response);
}

/// Only a rule that opts in can read or write the store.
pub(crate) fn cacheable(request: &Request) -> bool {
    match request.cache() {
        CacheRule::Forever => true,
        CacheRule::Ttl(ttl) => !ttl.is_zero(),
        _ => false,
    }
}

/// Give the store only a successful answer whose kept bytes hold no host secret.
pub(crate) fn store_answer(
    store: &dyn ResponseStore,
    policy: &NetworkPolicy,
    request: &Request,
    response: &Response,
) {
    let Response::Http {
        status: status @ 200..=299,
        headers,
        body,
        ..
    } = response
    else {
        return;
    };
    let no_store = headers.iter().any(|(name, value)| {
        name.eq_ignore_ascii_case("cache-control")
            && value
                .split(|&byte| byte == b',')
                .any(|part| part.trim_ascii().eq_ignore_ascii_case(b"no-store"))
    });
    if no_store || policy.holds_secret_value(body) {
        return;
    }
    let kept = headers
        .iter()
        .filter(|(name, _)| envelope_keeps_header(name))
        .map(|header @ (name, value)| {
            (!policy.holds_secret_value(name.as_bytes()) && !policy.holds_secret_value(value))
                .then(|| header.clone())
        })
        .collect::<Option<Vec<_>>>();
    if let Some(kept) = kept {
        store.store(request, &Response::http(*status, kept, body.clone()));
    }
}
