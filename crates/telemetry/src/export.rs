//! One running export: OpenTelemetry's SDK over Zuse's own HTTP client, which
//! remembers how the last request of each signal went.
use crate::plan::{Plan, Signal, Target};
use async_trait::async_trait;
use opentelemetry::{
    KeyValue,
    metrics::{Counter, Histogram, Meter, MeterProvider},
    trace::TracerProvider,
};
use opentelemetry_http::{Bytes, HttpClient, HttpError, Request, Response};
use opentelemetry_otlp::{
    MetricExporter, Protocol, SpanExporter, WithExportConfig, WithHttpConfig,
};
use opentelemetry_sdk::{
    Resource,
    metrics::{PeriodicReader, SdkMeterProvider},
    trace::{SdkTracer, SdkTracerProvider},
};
use std::{
    sync::{Arc, Mutex, PoisonError},
    time::{Duration, SystemTime},
};
use tokio::runtime::Handle;
use zuse_protocol::telemetry::{Problem, Sending};

/// A collector's answer says little; more than this is not one.
const MAX_ANSWER: usize = 64 * 1024;
/// Second bounds for a whole turn, from OpenTelemetry's conventions.
const TURN_SECONDS: &[f64] = &[
    0.1, 0.25, 0.5, 1., 2.5, 5., 10., 30., 60., 120., 300., 600., 1800., 3600., 7200.,
];
/// The same for one step of it.
const STEP_SECONDS: &[f64] = &[
    0.01, 0.025, 0.05, 0.1, 0.25, 0.5, 1., 2.5, 5., 10., 30., 60., 300., 600.,
];
const TOOL_CALLS: &[f64] = &[0., 1., 2., 5., 10., 20., 50., 100., 200., 500.];

/// How the last request of each signal went.
#[derive(Debug, Default)]
pub(crate) struct Health(Mutex<[Option<Result<i64, Problem>>; 2]>);

impl Health {
    fn note(&self, signal: Signal, outcome: Result<i64, Problem>) {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)[signal as usize] = Some(outcome);
    }

    /// One signal that fails is worth more words than one that works.
    pub fn sending(&self) -> Sending {
        let last = *self.0.lock().unwrap_or_else(PoisonError::into_inner);
        let mut sending = Sending::Ready;
        for outcome in last.into_iter().flatten() {
            match (outcome, &sending) {
                (Err(problem), _) => return Sending::Failing { problem },
                (Ok(at), Sending::Sent { at: before }) if at <= *before => {}
                (Ok(at), _) => sending = Sending::Sent { at },
            }
        }
        sending
    }
}

pub(crate) struct Export {
    tracers: Option<SdkTracerProvider>,
    meters: Option<SdkMeterProvider>,
    pub tracer: Option<SdkTracer>,
    pub instruments: Option<Instruments>,
    pub health: Arc<Health>,
}

pub(crate) struct Instruments {
    pub turn: Histogram<f64>,
    pub turn_tools: Histogram<u64>,
    pub model: Histogram<f64>,
    pub queue: Histogram<f64>,
    pub tool: Histogram<f64>,
    pub input_tokens: Counter<u64>,
    pub output_tokens: Counter<u64>,
    pub cache_read_tokens: Counter<u64>,
    pub cache_write_tokens: Counter<u64>,
    pub reasoning_tokens: Counter<u64>,
    pub cost: Counter<f64>,
}

impl Instruments {
    fn new(meter: &Meter) -> Self {
        let seconds = |name: &'static str, description: &'static str, bounds: &[f64]| {
            meter
                .f64_histogram(name)
                .with_unit("s")
                .with_description(description)
                .with_boundaries(bounds.to_vec())
                .build()
        };
        let tokens = |name: &'static str, description: &'static str| {
            meter
                .u64_counter(name)
                .with_unit("{token}")
                .with_description(description)
                .build()
        };
        Self {
            turn: seconds(
                "gen_ai.invoke_agent.duration",
                "How long an agent's turn took",
                TURN_SECONDS,
            ),
            turn_tools: meter
                .u64_histogram("gen_ai.invoke_agent.tool_calls")
                .with_unit("{tool_call}")
                .with_description("Tool calls in a turn")
                .with_boundaries(TOOL_CALLS.to_vec())
                .build(),
            model: seconds(
                "zuse.turn.model.duration",
                "Time in a turn with no tool running and no question open",
                TURN_SECONDS,
            ),
            queue: seconds(
                "zuse.turn.queue.duration",
                "Time between sending a message and the start of its turn",
                TURN_SECONDS,
            ),
            tool: seconds(
                "gen_ai.execute_tool.duration",
                "How long a tool call took",
                STEP_SECONDS,
            ),
            input_tokens: tokens(
                "gen_ai.client.inference.usage.input_tokens",
                "Input tokens, with cached ones",
            ),
            output_tokens: tokens(
                "gen_ai.client.inference.usage.output_tokens",
                "Output tokens, with reasoning",
            ),
            cache_read_tokens: tokens(
                "gen_ai.client.inference.usage.cache_read.input_tokens",
                "Input tokens read from the provider's cache",
            ),
            cache_write_tokens: tokens(
                "gen_ai.client.inference.usage.cache_write.input_tokens",
                "Input tokens written to the provider's cache",
            ),
            reasoning_tokens: tokens(
                "gen_ai.client.inference.usage.reasoning.output_tokens",
                "Output tokens spent on reasoning",
            ),
            cost: meter
                .f64_counter("zuse.usage.cost")
                .with_unit("USD")
                .with_description("What the tokens cost at the provider's list prices")
                .build(),
        }
    }
}

impl Export {
    pub fn start(plan: &Plan, version: &str, runtime: &Handle) -> Result<Self, Problem> {
        let health = Arc::new(Health::default());
        let resource = resource(version);
        let post = |signal, target: &Target| -> Result<Post, Problem> {
            Ok(Post {
                client: client()?,
                timeout: target.timeout,
                runtime: runtime.clone(),
                health: health.clone(),
                signal,
            })
        };
        let tracers = match &plan.traces {
            Some(target) => Some(
                SdkTracerProvider::builder()
                    .with_resource(resource.clone())
                    .with_batch_exporter(
                        SpanExporter::builder()
                            .with_http()
                            .with_http_client(post(Signal::Traces, target)?)
                            .with_endpoint(target.url.as_str())
                            .with_headers(target.headers.clone())
                            .with_protocol(protocol(target))
                            .with_timeout(target.timeout)
                            .build()
                            .map_err(|_| Problem::Other)?,
                    )
                    .build(),
            ),
            None => None,
        };
        let meters = match &plan.metrics {
            Some(target) => Some(
                SdkMeterProvider::builder()
                    .with_resource(resource)
                    .with_reader(
                        PeriodicReader::builder(
                            MetricExporter::builder()
                                .with_http()
                                .with_http_client(post(Signal::Metrics, target)?)
                                .with_endpoint(target.url.as_str())
                                .with_headers(target.headers.clone())
                                .with_protocol(protocol(target))
                                .with_timeout(target.timeout)
                                .build()
                                .map_err(|_| Problem::Other)?,
                        )
                        .build(),
                    )
                    .build(),
            ),
            None => None,
        };
        Ok(Self {
            tracer: tracers.as_ref().map(|provider| provider.tracer("zuse")),
            instruments: meters
                .as_ref()
                .map(|provider| Instruments::new(&provider.meter("zuse"))),
            tracers,
            meters,
            health,
        })
    }

    /// Sends what is left and stops. Blocks for as long as the collector
    /// takes, so it never runs on the engine's own threads.
    pub fn stop(&self) {
        if let Some(tracers) = &self.tracers {
            let _ = tracers.shutdown();
        }
        if let Some(meters) = &self.meters {
            let _ = meters.shutdown();
        }
    }
}

fn protocol(target: &Target) -> Protocol {
    if target.json {
        Protocol::HttpJson
    } else {
        Protocol::HttpBinary
    }
}

/// What sends the data: Zuse, its version and the kind of computer. Not the
/// computer's name. `OTEL_SERVICE_NAME` and `OTEL_RESOURCE_ATTRIBUTES` can say
/// more.
fn resource(version: &str) -> Resource {
    let named = Resource::builder()
        .build()
        .get(&"service.name".into())
        .is_some_and(|name| !name.as_str().starts_with("unknown_service"));
    let builder = Resource::builder().with_attributes([
        KeyValue::new("service.version", version.to_owned()),
        KeyValue::new("os.type", std::env::consts::OS),
        KeyValue::new("host.arch", std::env::consts::ARCH),
    ]);
    if named {
        builder.build()
    } else {
        builder.with_service_name("zuse").build()
    }
}

/// Redirects are refused: a key belongs to the address it was given for.
fn client() -> Result<reqwest::Client, Problem> {
    reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .build()
        .map_err(|_| Problem::Other)
}

/// Asks the collector to take an empty batch, as an exporter would send it.
pub(crate) async fn test(target: &Target) -> Result<(), Problem> {
    let mut request = Request::post(target.url.as_str()).header(
        "content-type",
        if target.json {
            "application/json"
        } else {
            "application/x-protobuf"
        },
    );
    for (name, value) in &target.headers {
        request = request.header(name, value);
    }
    let body = Bytes::from_static(if target.json { b"{}" } else { b"" });
    let request = request.body(body).map_err(|_| Problem::Address)?;
    let answer = send(client()?, request, target.timeout)
        .await
        .map_err(|error| problem(&error))?;
    refused(&answer).map_or(Ok(()), Err)
}

/// The exporters' HTTP client. They run on threads of their own; the request
/// runs on the engine's runtime.
#[derive(Debug)]
struct Post {
    client: reqwest::Client,
    timeout: Duration,
    runtime: Handle,
    health: Arc<Health>,
    signal: Signal,
}

#[async_trait]
impl HttpClient for Post {
    async fn send_bytes(&self, request: Request<Bytes>) -> Result<Response<Bytes>, HttpError> {
        let sent = self
            .runtime
            .spawn(send(self.client.clone(), request, self.timeout))
            .await?;
        let outcome = match &sent {
            Ok(answer) => refused(answer).map_or_else(|| Ok(now()), Err),
            Err(error) => Err(problem(error)),
        };
        self.health.note(self.signal, outcome);
        Ok(sent?)
    }
}

async fn send(
    client: reqwest::Client,
    request: Request<Bytes>,
    timeout: Duration,
) -> Result<Response<Bytes>, reqwest::Error> {
    let mut request = reqwest::Request::try_from(request.map(reqwest::Body::from))?;
    *request.timeout_mut() = Some(timeout);
    let mut answer = client.execute(request).await?;
    let mut body = Vec::new();
    while let Some(part) = answer.chunk().await? {
        if body.len() + part.len() > MAX_ANSWER {
            break;
        }
        body.extend_from_slice(&part);
    }
    let mut response = Response::new(Bytes::from(body));
    *response.status_mut() = answer.status();
    *response.headers_mut() = answer.headers().clone();
    Ok(response)
}

fn refused(answer: &Response<Bytes>) -> Option<Problem> {
    (!answer.status().is_success()).then(|| Problem::Refused {
        status: answer.status().as_u16(),
    })
}

fn problem(error: &reqwest::Error) -> Problem {
    if error.is_timeout() {
        Problem::TimedOut
    } else if error.is_builder() {
        Problem::Address
    } else {
        Problem::Unreachable
    }
}

fn now() -> i64 {
    SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)
        .map_or(0, |since| since.as_millis() as i64)
}
