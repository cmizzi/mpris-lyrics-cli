#[derive(Debug, Default, PartialEq, Eq)]
pub struct CookieValues {
    pub sp_dc: Option<String>,
    pub sp_key: Option<String>,
}

pub fn parse_cookie_header(header: &str) -> CookieValues {
    let mut values = CookieValues::default();

    for part in header.split(';') {
        let fragment = part.trim();
        if fragment.is_empty() {
            continue;
        }

        let mut split = fragment.splitn(2, '=');
        let name = split.next().unwrap_or_default().trim();
        let value = split.next().unwrap_or_default().trim();

        if value.is_empty() {
            continue;
        }

        match name {
            "sp_dc" if values.sp_dc.is_none() => {
                values.sp_dc = Some(value.to_string());
            }
            "sp_key" if values.sp_key.is_none() => {
                values.sp_key = Some(value.to_string());
            }
            _ => {}
        }
    }

    values
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_cookie_header_with_both_values() {
        let header = "foo=bar; sp_dc=abc123 ; sp_key=xyz ; other=value";
        let parsed = parse_cookie_header(header);
        assert_eq!(
            parsed,
            CookieValues {
                sp_dc: Some("abc123".into()),
                sp_key: Some("xyz".into()),
            }
        );
    }

    #[test]
    fn returns_defaults_when_missing() {
        let parsed = parse_cookie_header("session=value; foo=bar");
        assert_eq!(parsed, CookieValues::default());
    }

    #[test]
    fn ignores_empty_pairs() {
        let parsed = parse_cookie_header("sp_dc=abc;; sp_key=");
        assert_eq!(
            parsed,
            CookieValues {
                sp_dc: Some("abc".into()),
                sp_key: None,
            }
        );
    }
}
