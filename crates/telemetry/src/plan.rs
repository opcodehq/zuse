//! Where traces and metrics go: the saved settings, with the standard
//! OpenTelemetry variables on top.
use reqwest::{
    Url,
    header::{HeaderName, HeaderValue},
};
use serde::{Deserialize, Serialize};
use std::{collections::HashMap, time::Duration};
use zuse_protocol::telemetry::Problem;

/// The settings file. It can hold a collector's key, so only its owner may
/// read it.
#[derive(Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub(crate) struct Saved {
    pub enabled: bool,
    pub endpoint: String,
    /// `name=value` pairs with commas between them, as in
    /// `OTEL_EXPORTER_OTLP_HEADERS`.
    pub headers: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Signal {
    Traces,
    Metrics,
}

impl Signal {
    pub const BOTH: [Self; 2] = [Self::Traces, Self::Metrics];

    fn path(self) -> &'static str {
        match self {
            Self::Traces => "v1/traces",
            Self::Metrics => "v1/metrics",
        }
    }

    /// The variable for this signal alone, then the one for all of them.
    fn read(self, what: &str, variable: &dyn Fn(&str) -> Option<String>) -> Option<String> {
        let own = match self {
            Self::Traces => "TRACES",
            Self::Metrics => "METRICS",
        };
        let read = |name: String| variable(&name).filter(|value| !value.trim().is_empty());
        read(format!("OTEL_EXPORTER_OTLP_{own}_{what}"))
            .or_else(|| read(format!("OTEL_EXPORTER_OTLP_{what}")))
    }

    fn turned_off(self, variable: &dyn Fn(&str) -> Option<String>) -> bool {
        let name = match self {
            Self::Traces => "OTEL_TRACES_EXPORTER",
            Self::Metrics => "OTEL_METRICS_EXPORTER",
        };
        variable(name).is_some_and(|value| value.trim() == "none")
    }
}

/// One signal's destination.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Target {
    pub url: Url,
    pub headers: HashMap<String, String>,
    pub json: bool,
    pub timeout: Duration,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct Plan {
    pub traces: Option<Target>,
    pub metrics: Option<Target>,
    /// Why something that should be sent can't be.
    pub problem: Option<Problem>,
    /// The address that a variable set.
    pub environment: Option<String>,
}

impl Plan {
    pub fn new(saved: &Saved, variable: &dyn Fn(&str) -> Option<String>) -> Self {
        let mut plan = Self::default();
        if variable("OTEL_SDK_DISABLED")
            .is_some_and(|value| value.trim().eq_ignore_ascii_case("true"))
        {
            return plan;
        }
        for signal in Signal::BOTH {
            if signal.turned_off(variable) {
                continue;
            }
            if plan.environment.is_none() {
                plan.environment = signal.read("ENDPOINT", variable).map(shown);
            }
            let target = match target(signal, saved, variable) {
                Ok(Some(target)) => target,
                Ok(None) => continue,
                Err(problem) => {
                    plan.problem = Some(problem);
                    continue;
                }
            };
            match signal {
                Signal::Traces => plan.traces = Some(target),
                Signal::Metrics => plan.metrics = Some(target),
            }
        }
        plan
    }

    pub fn targets(&self) -> impl Iterator<Item = &Target> {
        self.traces.iter().chain(&self.metrics)
    }
}

fn target(
    signal: Signal,
    saved: &Saved,
    variable: &dyn Fn(&str) -> Option<String>,
) -> Result<Option<Target>, Problem> {
    let own = match signal {
        Signal::Traces => "OTEL_EXPORTER_OTLP_TRACES_ENDPOINT",
        Signal::Metrics => "OTEL_EXPORTER_OTLP_METRICS_ENDPOINT",
    };
    let own = variable(own).filter(|value| !value.trim().is_empty());
    let shared = signal.read("ENDPOINT", variable);
    let (url, saved_headers) = match (own, shared) {
        // The one for a single signal is used as it is.
        (Some(own), _) => (address(&own)?, ""),
        (None, Some(shared)) => (under(address(&shared)?, signal), ""),
        (None, None) if saved.enabled => (
            under(address(&saved.endpoint)?, signal),
            saved.headers.as_str(),
        ),
        (None, None) => return Ok(None),
    };
    // Saved headers go to the saved address only: a variable may point
    // anywhere.
    let mut all = headers(saved_headers)?;
    if let Some(set) = signal.read("HEADERS", variable) {
        all.extend(headers(&set)?);
    }
    let json = match signal.read("PROTOCOL", variable).as_deref().map(str::trim) {
        None | Some("http/protobuf") => false,
        Some("http/json") => true,
        Some(_) => return Err(Problem::Protocol),
    };
    let timeout = signal
        .read("TIMEOUT", variable)
        .and_then(|value| value.trim().parse().ok())
        .map_or(Duration::from_secs(10), Duration::from_millis);
    Ok(Some(Target {
        url,
        headers: all,
        json,
        timeout,
    }))
}

/// An address for people to read, without a password that is part of it.
fn shown(value: String) -> String {
    match address(&value) {
        Ok(mut url) if !url.username().is_empty() || url.password().is_some() => {
            let _ = url.set_username("");
            let _ = url.set_password(None);
            url.into()
        }
        _ => value,
    }
}

fn address(value: &str) -> Result<Url, Problem> {
    Url::parse(value.trim())
        .ok()
        .filter(|url| matches!(url.scheme(), "http" | "https") && url.has_host())
        .ok_or(Problem::Address)
}

/// `address` with the signal's own path. People also paste one with that path
/// already on it.
fn under(mut address: Url, signal: Signal) -> Url {
    let mut base = address.path().trim_end_matches('/');
    for signal in Signal::BOTH {
        base = base
            .strip_suffix(signal.path())
            .unwrap_or(base)
            .trim_end_matches('/');
    }
    let path = format!("{base}/{}", signal.path());
    address.set_path(&path);
    address
}

/// `name=value,name=value`, with percent-encoded values.
pub(crate) fn headers(list: &str) -> Result<HashMap<String, String>, Problem> {
    list.split(',')
        .map(str::trim)
        .filter(|pair| !pair.is_empty())
        .map(|pair| {
            let (name, value) = pair.split_once('=').ok_or(Problem::Headers)?;
            let name = name.trim();
            let value = percent_encoding::percent_decode_str(value.trim())
                .decode_utf8()
                .map_err(|_| Problem::Headers)?;
            HeaderName::try_from(name).map_err(|_| Problem::Headers)?;
            HeaderValue::from_str(&value).map_err(|_| Problem::Headers)?;
            Ok((name.to_owned(), value.into_owned()))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn plan(saved: Saved, set: &[(&str, &str)]) -> Plan {
        Plan::new(&saved, &|name| {
            set.iter()
                .find(|(key, _)| *key == name)
                .map(|(_, value)| (*value).to_owned())
        })
    }

    fn saved(endpoint: &str, headers: &str) -> Saved {
        Saved {
            enabled: true,
            endpoint: endpoint.into(),
            headers: headers.into(),
        }
    }

    fn urls(plan: &Plan) -> Vec<&str> {
        plan.targets().map(|target| target.url.as_str()).collect()
    }

    #[test]
    fn nothing_is_sent_until_someone_asks_for_it() {
        assert_eq!(plan(Saved::default(), &[]), Plan::default());
        let off = Saved {
            enabled: false,
            ..saved("http://localhost:4318", "")
        };
        assert_eq!(plan(off, &[]), Plan::default());
    }

    #[test]
    fn a_saved_address_gets_the_paths_of_both_signals() {
        for address in [
            "http://localhost:4318",
            " http://localhost:4318/ ",
            "http://localhost:4318/v1/traces",
            "http://localhost:4318/v1/metrics/",
        ] {
            assert_eq!(
                urls(&plan(saved(address, ""), &[])),
                [
                    "http://localhost:4318/v1/traces",
                    "http://localhost:4318/v1/metrics"
                ],
                "{address}"
            );
        }
        assert_eq!(
            urls(&plan(saved("https://collector.example/otlp", ""), &[])),
            [
                "https://collector.example/otlp/v1/traces",
                "https://collector.example/otlp/v1/metrics"
            ]
        );
    }

    #[test]
    fn variables_turn_it_on_and_win_over_saved_settings() {
        let shared = [("OTEL_EXPORTER_OTLP_ENDPOINT", "http://collector:4318")];
        let from_variables = plan(Saved::default(), &shared);
        assert_eq!(
            urls(&from_variables),
            [
                "http://collector:4318/v1/traces",
                "http://collector:4318/v1/metrics"
            ]
        );
        assert_eq!(
            from_variables.environment.as_deref(),
            Some("http://collector:4318")
        );
        let with_password = [(
            "OTEL_EXPORTER_OTLP_ENDPOINT",
            "https://me:secret@collector.example/",
        )];
        assert_eq!(
            plan(Saved::default(), &with_password)
                .environment
                .as_deref(),
            Some("https://collector.example/")
        );
        // The saved key belongs to the saved address.
        let both = plan(saved("https://saved.example", "x-key=secret"), &shared);
        assert_eq!(both, from_variables);
    }

    #[test]
    fn one_signal_can_go_somewhere_else() {
        let split = plan(
            saved("https://saved.example", "x-key=secret"),
            &[(
                "OTEL_EXPORTER_OTLP_TRACES_ENDPOINT",
                "http://traces:4318/custom",
            )],
        );
        assert_eq!(
            urls(&split),
            [
                "http://traces:4318/custom",
                "https://saved.example/v1/metrics"
            ]
        );
        assert!(split.traces.unwrap().headers.is_empty());
        assert_eq!(split.metrics.unwrap().headers["x-key"], "secret");
    }

    #[test]
    fn the_standard_switches_turn_it_off() {
        let on = saved("http://localhost:4318", "");
        assert_eq!(
            plan(on.clone(), &[("OTEL_SDK_DISABLED", "true")]),
            Plan::default()
        );
        assert_eq!(
            urls(&plan(on, &[("OTEL_TRACES_EXPORTER", "none")])),
            ["http://localhost:4318/v1/metrics"]
        );
    }

    #[test]
    fn protocol_headers_and_timeout_come_from_the_variables() {
        let set = plan(
            Saved::default(),
            &[
                ("OTEL_EXPORTER_OTLP_ENDPOINT", "http://collector:4318"),
                (
                    "OTEL_EXPORTER_OTLP_HEADERS",
                    "Authorization=Bearer%20abc, x-team=one",
                ),
                ("OTEL_EXPORTER_OTLP_PROTOCOL", "http/json"),
                ("OTEL_EXPORTER_OTLP_METRICS_TIMEOUT", "2000"),
            ],
        );
        let traces = set.traces.unwrap();
        assert_eq!(traces.headers["Authorization"], "Bearer abc");
        assert_eq!(traces.headers["x-team"], "one");
        assert!(traces.json);
        assert_eq!(traces.timeout, Duration::from_secs(10));
        assert_eq!(set.metrics.unwrap().timeout, Duration::from_secs(2));
    }

    #[test]
    fn a_setting_that_cannot_work_says_why() {
        for (settings, variables, problem) in [
            (saved("localhost:4318", ""), vec![], Problem::Address),
            (saved("", ""), vec![], Problem::Address),
            (
                saved("http://localhost:4318", "Bearer abc"),
                vec![],
                Problem::Headers,
            ),
            (
                saved("http://localhost:4318", ""),
                vec![("OTEL_EXPORTER_OTLP_PROTOCOL", "grpc")],
                Problem::Protocol,
            ),
        ] {
            let plan = plan(settings, &variables);
            assert_eq!(plan.problem, Some(problem));
            assert_eq!(plan.targets().count(), 0);
        }
    }
}
