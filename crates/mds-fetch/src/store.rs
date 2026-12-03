//! The optional response store of a native host.

use std::fmt::Debug;

use mds::{envelope_keeps_header, CacheRule, MdsError, Method, NetworkPolicy, Request, Response};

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

/// Only a non-effect request with an active cache rule can read or write the store.
pub(crate) fn cacheable(request: &Request) -> bool {
    cacheable_for(request.method(), request.cache())
}

fn cacheable_for(method: Method, rule: CacheRule) -> bool {
    if method.is_effect() {
        return false;
    }
    match rule {
        CacheRule::Forever => true,
        CacheRule::Ttl(ttl) => !ttl.is_zero(),
        _ => false,
    }
}

/// Check the raw body and the names and values of the headers the envelope keeps.
pub(crate) fn answer_holds_secret(policy: &NetworkPolicy, response: &Response) -> bool {
    let Response::Http { headers, body, .. } = response else {
        return false;
    };
    policy.holds_secret_value(body)
        || headers.iter().any(|(name, value)| {
            envelope_keeps_header(name)
                && (policy.holds_secret_value(name.as_bytes()) || policy.holds_secret_value(value))
        })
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
    if no_store || answer_holds_secret(policy, response) {
        return;
    }
    let kept = headers
        .iter()
        .filter(|(name, _)| envelope_keeps_header(name))
        .cloned()
        .collect();
    store.store(request, &Response::http(*status, kept, body.clone()));
}

#[cfg(test)]
mod tests {
    use super::{cacheable_for, CacheRule, Method};

    #[test]
    fn an_effect_request_with_an_active_rule_is_not_cacheable() {
        let rule = CacheRule::Forever;
        assert!(cacheable_for(Method::Get, rule), "GET can use the store");
        assert!(
            !cacheable_for(Method::Post, rule),
            "POST cannot use the store"
        );
    }
}
