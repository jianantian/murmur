// Preserve the existing HTTP validation envelope, including query vs body locations.
use super::*;
pub fn issue(location: &str, key: &str, kind: &str, msg: &str, input: V, ctx: V) -> Error {
    let mut e = json!({"type":kind,"loc":[location,key],"msg":msg,"input":input});
    if !ctx.is_null() {
        e["ctx"] = ctx;
    }
    Error(422, json!({"detail":[e]}))
}
pub fn length(key: &str, s: &str, trim: bool, max: usize) -> Result<()> {
    let v = if trim { s.trim() } else { s };
    if v.is_empty() {
        return Err(issue(
            "body",
            key,
            "string_too_short",
            "String should have at least 1 character",
            json!(s),
            json!({"min_length":1}),
        ));
    }
    if v.chars().count() > max {
        return Err(issue(
            "body",
            key,
            "string_too_long",
            &format!("String should have at most {max} characters"),
            json!(s),
            json!({"max_length":max}),
        ));
    }
    Ok(())
}
pub fn pattern(key: &str, s: &str, re: &str) -> Error {
    issue(
        "body",
        key,
        "string_pattern_mismatch",
        &format!("String should match pattern '{re}'"),
        json!(s),
        json!({"pattern":re}),
    )
}
pub fn boolean(s: &str) -> Option<bool> {
    match s.to_ascii_lowercase().as_str() {
        "1" | "true" | "yes" | "on" | "t" | "y" => Some(true),
        "0" | "false" | "no" | "off" | "f" | "n" => Some(false),
        _ => None,
    }
}
pub fn bad_bool(loc: &str, k: &str, v: V) -> Error {
    issue(
        loc,
        k,
        "bool_parsing",
        "Input should be a valid boolean, unable to interpret input",
        v,
        V::Null,
    )
}
pub(super) struct Body<T>(pub T);
pub trait Command: serde::de::DeserializeOwned {
    const REQUIRED: &'static [&'static str];
    const OPTIONAL: &'static [&'static str] = &[];
    const STRICT: bool = false;
}
impl<T: Command, S: Send + Sync> FromRequest<S> for Body<T> {
    type Rejection = Error;
    async fn from_request(mut req: Request, s: &S) -> Result<Self> {
        req.headers_mut()
            .entry(header::CONTENT_TYPE)
            .or_insert(header::HeaderValue::from_static("application/json"));
        let Json(mut value) = Json::<V>::from_request(req, s)
            .await
            .map_err(|_| invalid())?;
        if !value.is_object() {
            return Err(invalid());
        }
        let mut errors = vec![];
        for &k in T::REQUIRED.iter().chain(T::OPTIONAL) {
            let Some(v) = value.get_mut(k) else {
                if T::REQUIRED.contains(&k) {
                    errors.push(issue(
                        "body",
                        k,
                        "missing",
                        "Field required",
                        value.clone(),
                        V::Null,
                    ));
                }
                continue;
            };
            if matches!(k, "force" | "accept" | "enabled") {
                if !v.is_boolean() {
                    if let Some(b) = v.as_str().and_then(boolean).or_else(|| match v.as_i64() {
                        Some(0) => Some(false),
                        Some(1) => Some(true),
                        _ => None,
                    }) {
                        *v = json!(b)
                    } else {
                        errors.push(bad_bool("body", k, v.clone()))
                    }
                }
            } else if !v.is_string()
                && !(v.is_null() && matches!(k, "title" | "visibility" | "date"))
            {
                errors.push(issue(
                    "body",
                    k,
                    "string_type",
                    "Input should be a valid string",
                    v.clone(),
                    V::Null,
                ))
            }
        }
        if T::STRICT {
            for (k, v) in value.as_object().unwrap() {
                if !T::REQUIRED.contains(&k.as_str()) && !T::OPTIONAL.contains(&k.as_str()) {
                    errors.push(issue(
                        "body",
                        k,
                        "extra_forbidden",
                        "Extra inputs are not permitted",
                        v.clone(),
                        V::Null,
                    ))
                }
            }
        }
        if !errors.is_empty() {
            return Err(Error(
                422,
                json!({"detail":errors.into_iter().map(|e|e.1["detail"][0].clone()).collect::<Vec<_>>()}),
            ));
        }
        serde_json::from_value(value)
            .map(Self)
            .map_err(|_| invalid())
    }
}
