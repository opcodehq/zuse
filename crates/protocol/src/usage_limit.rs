//! Explicit provider quota notices and their supplied relative reset time.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct UsageLimitNotice {
    pub resets_at: Option<i64>,
}

impl UsageLimitNotice {
    pub fn parse(text: &str, at_ms: i64) -> Option<Self> {
        let text = text.to_ascii_lowercase();
        // Require the provider's notice, not a discussion of rate limits.
        if !text.contains("usage limit reached")
            || !text.contains("you have reached your current quota")
        {
            return None;
        }
        let resets_at = text
            .split_once("your limit will reset in ")
            .and_then(|(_, rest)| {
                let sentence = rest.split(['.', '\n']).next()?;
                let words: Vec<_> = sentence
                    .split(|c: char| c.is_whitespace() || c == ',')
                    .filter(|word| !word.is_empty())
                    .collect();
                let mut seconds = 0i64;
                let mut count = 0;
                let mut words = words.iter().copied().peekable();
                while let Some(word) = words.next() {
                    if word == "and" {
                        continue;
                    }
                    let value = word.parse::<i64>().ok()?;
                    if value < 0 {
                        return None;
                    }
                    let unit = match words.next()? {
                        "hour" | "hours" => 3600,
                        "minute" | "minutes" => 60,
                        "second" | "seconds" => 1,
                        _ => return None,
                    };
                    seconds = seconds.checked_add(value.checked_mul(unit)?)?;
                    count += 1;
                }
                (count > 0 && seconds > 0)
                    .then_some(seconds)
                    .and_then(|seconds| at_ms.checked_add(seconds.checked_mul(1000)?))
            });
        Some(Self { resets_at })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn quota_notice_uses_the_supplied_reset_duration() {
        let text = "Usage Limit Reached\n\nYou have reached your current quota for this period. Your limit will reset in 2 hours, 31 minutes.";
        assert_eq!(
            UsageLimitNotice::parse(text, 1000).unwrap().resets_at,
            Some(9_061_000)
        );
        assert!(UsageLimitNotice::parse("Explain usage limit reached", 1000).is_none());
        for suffix in [
            "",
            " Your limit will reset in a while.",
            " Your limit will reset in 999999999999999999 hours.",
            " Your limit will reset in 0 seconds.",
        ] {
            let text = format!("Usage Limit Reached. You have reached your current quota.{suffix}");
            assert_eq!(
                UsageLimitNotice::parse(&text, 1000).unwrap().resets_at,
                None
            );
        }
    }
}
