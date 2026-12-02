//! Runs a transfer machine against the instance: sends what it asks for, in
//! the order it asks, and gives it each answer.

use std::sync::atomic::Ordering;
use std::time::Duration;

use marfa_core::CoreError;
use marfa_transfer::{Answer, Machine, Method, Report, Request, Step};
use serde_json::Value;

use crate::error::CliError;
use crate::interrupt;
use crate::remote::Remote;
use crate::remote::request::Request as Call;

const STOPPED: &str =
    "Stopped by Ctrl-C. What was saved before it stands, and the rest was not sent.";

/// How a run ended.
pub enum Ended {
    /// The machine finished, however much it saved.
    Finished(Box<Report>),
    /// Ctrl-C was pressed between two requests.
    Stopped(Box<Report>),
    /// A request failed in a way that no other would fare better in: the
    /// report is what had been saved by then.
    Failed(Box<Report>, CliError),
}

/// What a request the machine named becomes for the command line's client.
pub fn call_of(request: &Request) -> Call {
    let segments: Vec<&str> = request.path.trim_start_matches('/').split('/').collect();
    let mut call = match request.method {
        Method::Get => Call::get(&segments),
        Method::Post => Call::post(&segments),
    };
    for (name, value) in &request.query {
        call = call.query(name, value.clone());
    }
    if let Some(body) = &request.body {
        call = call.json(body.clone());
    }
    if let Some(key) = &request.idempotency_key {
        call = call.header("Idempotency-Key", key.clone());
    }
    // A question asked in a body changes nothing.
    if request.method == Method::Post && request.path == "/items/bulk-get" {
        call = call.reading();
    }
    call
}

/// What came of a request.
enum Got {
    Answer(Answer),
    /// Marfa refused the key: the machine is told what was said, and the run
    /// ends with the error, since no request after it fares differently.
    Refusal(Answer, CliError),
    /// The run ends with this error, and no answer is known.
    Failed(CliError),
}

/// What a request the machine named got. A connection that fails is an
/// answer that did not come: the machine decides what that means for the
/// records the request carried.
fn answer(remote: &Remote, request: &Request) -> Got {
    match remote.answered(&call_of(request)) {
        Ok((status, body, retry_after)) => Got::Answer(Answer::Reply {
            status,
            body,
            retry_after,
        }),
        Err(CliError::Core(CoreError::Network(_) | CoreError::ConnectionRefused { .. })) => {
            Got::Answer(Answer::Lost)
        }
        Err(CliError::Core(CoreError::Unnamed {
            status,
            retry_after_seconds,
            ..
        })) => Got::Answer(Answer::Reply {
            status,
            body: Value::Null,
            retry_after: retry_after_seconds,
        }),
        Err(
            error @ CliError::Refused {
                status: status @ (401 | 403),
                ..
            },
        ) => {
            let CliError::Refused {
                code,
                message,
                details,
                retry_after_seconds,
                ..
            } = &error
            else {
                unreachable!()
            };
            let body = serde_json::json!({
                "error": { "code": code, "message": message, "details": details },
            });
            let reply = Answer::Reply {
                status,
                body,
                retry_after: *retry_after_seconds,
            };
            Got::Refusal(reply, error)
        }
        Err(error) => Got::Failed(error),
    }
}

/// Waits, in slices, so a stop is seen within a fifth of a second. False when
/// a stop came first.
fn wait(seconds: u64, watching: bool) -> bool {
    let until = std::time::Instant::now() + Duration::from_secs(seconds);
    while std::time::Instant::now() < until {
        if watching && interrupt::stop().load(Ordering::Acquire) {
            return false;
        }
        std::thread::sleep(Duration::from_millis(200));
    }
    true
}

/// Records a batch of writes carries, for a line of progress.
fn records_in(request: &Request) -> usize {
    let Some(body) = &request.body else { return 0 };
    for key in ["operations", "items"] {
        if let Some(Value::Array(held)) = body.get(key) {
            return held.len();
        }
    }
    0
}

/// Runs the machine from `step` to its end. With `watching`, Ctrl-C is
/// looked for before each request, so no request is cut off and none is
/// left without its answer.
pub fn run(
    machine: &mut Machine,
    first: Step,
    remote: &Remote,
    watching: bool,
    said: &mut dyn FnMut(&str),
) -> Ended {
    let mut step = first;
    let mut saved = 0usize;
    loop {
        let request = match step {
            Step::Done(report) => return Ended::Finished(report),
            Step::Send(request) => request,
        };
        let stopped = || watching && interrupt::stop().load(Ordering::Acquire);
        if stopped() {
            return Ended::Stopped(Box::new(machine.interrupt_unsent(STOPPED.into())));
        }
        if request.delay_secs > 0 {
            said(&format!(
                "Waiting {} s before sending again.",
                request.delay_secs
            ));
            if !wait(request.delay_secs, watching) {
                return Ended::Stopped(Box::new(machine.interrupt_unsent(STOPPED.into())));
            }
        }
        let answered = match answer(remote, &request) {
            Got::Answer(answered) => answered,
            Got::Refusal(reply, error) => {
                // What the key was refused is recorded as refused, and the
                // batches after it are never sent.
                let report = match machine.feed(reply) {
                    Step::Done(report) => *report,
                    Step::Send(_) => {
                        machine.interrupt_unsent(format!("The import ended early: {error}"))
                    }
                };
                return Ended::Failed(Box::new(report), error);
            }
            Got::Failed(error) => {
                // A write that was sent has an outcome the machine settles
                // by reading, which this run will not do: it ends the run
                // with that write's records unsettled.
                let report = match machine.feed(Answer::Lost) {
                    Step::Done(report) => *report,
                    Step::Send(_) => {
                        machine.interrupt_unsent(format!("The import ended early: {error}"))
                    }
                };
                return Ended::Failed(Box::new(report), error);
            }
        };
        let written = request.method == Method::Post && request.path != "/items/bulk-get";
        let accepted = matches!(
            &answered,
            Answer::Reply {
                status: 200 | 201,
                ..
            }
        );
        if written && accepted {
            saved += records_in(&request);
            if saved > 0 {
                said(&format!(
                    "sent {} so far",
                    super::show::counted(saved, "records")
                ));
            }
        }
        step = machine.feed(answered);
    }
}
