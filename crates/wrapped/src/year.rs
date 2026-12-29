//! One computer's year.
use chrono::{DateTime, Datelike, Local, NaiveDateTime, Timelike, Utc};
use chrono_tz::Tz;
use std::collections::{BTreeMap, BTreeSet, HashMap};
use zuse_protocol::{
    interns::Intern,
    model_names,
    presentation::intern_mascots::default_avatar,
    pull_request_links::{ClaimSource, OwnedPullRequest},
    usage::MeteredRecord,
    voice::is_orchestrator_chat,
    wrapped::*,
};
use zuse_usage::{Data, aggregate::AttributedRecord};

/// What a computer knows about its chats.
pub struct Sources<'a> {
    pub data: &'a Data,
    /// The Intern a chat worked for, by chat id.
    pub intern_chats: &'a HashMap<String, String>,
    /// The Interns at home on this computer.
    pub interns: &'a [Intern],
    /// Pull requests the chats of this computer own.
    pub pull_requests: &'a [OwnedPullRequest],
    /// The usage of its chats.
    pub usage: &'a [AttributedRecord],
}

/// Adds up `request.year` in the reader's timezone.
pub fn year(request: &YearRequest, sources: Sources) -> Result<Year, String> {
    let zone = request
        .timezone
        .as_deref()
        .map(str::parse::<Tz>)
        .transpose()
        .map_err(|_| "Unknown timezone.")?;
    let local = |at: DateTime<Utc>| match &zone {
        Some(zone) => at.with_timezone(zone).naive_local(),
        None => at.with_timezone(&Local).naive_local(),
    };
    let within = |at: NaiveDateTime| at.year() == request.year;

    let mut out = Year::default();
    let mut chats = BTreeSet::new();
    let mut interns: BTreeMap<&str, InternYear> = BTreeMap::new();
    for turn in &sources.data.turns {
        let started = local(turn.started_at);
        if !within(started) || is_orchestrator_chat(&turn.chat_id) {
            continue;
        }
        let worked_ms = turn.worked.num_milliseconds().max(0) as u64;
        chats.insert(turn.chat_id.as_str());
        let day = out.days.entry(started.date()).or_default();
        day.turns += 1;
        day.worked_ms += worked_ms;
        out.hours[started.hour() as usize] += 1;
        let model = model_name(&turn.model);
        if let Some(model) = &model {
            *out.models.entry(model.clone()).or_default() += 1;
        }
        if out.longest.as_ref().is_none_or(|l| l.worked_ms < worked_ms) {
            out.longest = Some(LongestTurn {
                worked_ms,
                day: started.date(),
                model,
            });
        }
        if let Some(id) = sources.intern_chats.get(&turn.chat_id) {
            let intern = interns.entry(id).or_default();
            intern.turns += 1;
            intern.worked_ms += worked_ms;
        }
    }
    out.chats = chats.len() as u32;
    out.interns = interns
        .into_iter()
        .map(|(id, intern)| InternYear {
            id: id.to_owned(),
            face: sources.interns.iter().find(|i| i.id == id).map(face),
            ..intern
        })
        .collect();
    out.pull_requests = pull_requests(&sources, |at| within(local(at)));
    for row in sources.usage {
        let started = local(row.usage.started_at);
        if within(started) && !is_orchestrator_chat(&row.chat_id) {
            spend(&mut out.spent, started.month0() as usize, &row.usage);
        }
    }
    Ok(out)
}

fn spend(spent: &mut Spent, month: usize, usage: &MeteredRecord) {
    let tokens = &usage.tokens;
    spent.tokens[month] += tokens.total();
    spent.written += tokens.output_tokens + tokens.reasoning_tokens;
    match usage
        .cost_usd
        .filter(|cost| cost.is_finite() && *cost >= 0.)
    {
        Some(cost) => {
            let model = model_name(&usage.model).unwrap_or_else(|| usage.model.clone());
            *spent.cost.entry(model).or_default() += cost;
        }
        None => spent.unpriced |= tokens.total() > 0,
    }
}

/// The name people know a model by, without a variant such as `[1m]`.
fn model_name(id: &str) -> Option<String> {
    let id = id.split('[').next().unwrap_or(id).trim();
    (!matches!(id, "" | "default" | "auto" | "unknown")).then(|| model_names::name(id, None))
}

fn face(intern: &Intern) -> InternFace {
    InternFace {
        name: intern.config.name.clone(),
        avatar: intern
            .config
            .avatar
            .clone()
            .unwrap_or_else(|| default_avatar(&intern.id)),
        image: intern.config.avatar_image.clone(),
    }
}

/// Those seen being opened in a chat, and those the cloud says a chat opened.
fn pull_requests(sources: &Sources, within: impl Fn(DateTime<Utc>) -> bool) -> PullRequests {
    let key = |repository: &str, number| (repository.to_ascii_lowercase(), number);
    let states: HashMap<_, _> = sources
        .pull_requests
        .iter()
        .map(|pr| (key(&pr.repository, pr.number), pr.state.as_str()))
        .collect();
    let seen = sources
        .data
        .pull_requests
        .iter()
        .filter(|pr| within(pr.opened_at))
        .map(|pr| key(&pr.repository, pr.number));
    let claimed = sources
        .pull_requests
        .iter()
        .filter(|pr| pr.claimed_by == ClaimSource::Created)
        .filter(|pr| DateTime::from_timestamp_millis(pr.claimed_at).is_some_and(&within))
        .map(|pr| key(&pr.repository, pr.number));
    let opened: BTreeSet<_> = seen.chain(claimed).collect();
    let merged = opened
        .iter()
        .map(|pr| states.get(pr).map(|state| u32::from(*state == "merged")))
        .sum();
    PullRequests {
        opened: opened.len() as u32,
        merged,
    }
}
