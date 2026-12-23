use blance_client::RequestQuery;
use blance_common::{Id, Req};
use blance_shapes::{Code, LineKind, Receipt, RequestRow, RequestState};

use super::account::{facts, quiet};
use crate::app::App;
use crate::args::Requests;
use crate::fail::{Done, Failure};
use crate::screen::paint::{Ink, cause, request_state};
use crate::screen::table::{Cell, Column, Table};
use crate::screen::text::{count, duration, rate, rp, rp_exact, seconds};

pub async fn list(app: &mut App, args: &Requests) -> Done {
    let account = app.account().await?;
    let query = RequestQuery { limit: Some(args.limit), only_failed: args.failed, cursor: None };
    let page = account.requests(&query).await?;
    if app.out.json {
        return app.out.as_json(&page);
    }
    if page.data.is_empty() {
        return app.out.say(if args.failed { "No request has failed." } else { "There is no request yet." });
    }
    let when = app.when(&account).await?;
    let mut table = Table::new(vec![
        Column::new("WHEN"),
        Column::new("MODEL").flexible(),
        Column::new("KEY").flexible().leave_out(5),
        Column::new("STATE").shortens().leave_out(1),
        Column::new("INPUT").right().leave_out(4),
        Column::new("OUTPUT").right().leave_out(3),
        Column::new("COST").right().shortens(),
        Column::new("NUMBER").leave_out(2),
    ]);
    for row in &page.data {
        table.row(vec![
            Cell::new(when.moment(row.at)),
            Cell::new(&row.model),
            Cell::new(&row.key_name),
            state(row, app.out.term.signs),
            Cell::new(count(row.input_tokens)),
            Cell::new(count(row.output_tokens)),
            cost(row),
            Cell::new(row.id.to_string()).ink(Ink::Quiet),
        ]);
    }
    app.out.table(&table)
}

/// The state, and for a failure its cause instead of the word "Failed".
fn state(row: &RequestRow, signs: bool) -> Cell {
    let mut said = request_state(row.state);
    if row.state == RequestState::Failed {
        said.word = row.error_code.as_deref().map_or(said.word, cause);
    }
    Cell::state(said, signs)
}

fn cost(row: &RequestRow) -> Cell {
    let amount = match row.state {
        RequestState::Running => {
            let held = rp(row.held_idr_micro);
            return Cell::new(format!("{held} held")).ink(Ink::Quiet).short(held);
        }
        RequestState::Failed | RequestState::Lost => return Cell::new("free").ink(Ink::Quiet).short("free"),
        _ => rp(row.cost_idr_micro),
    };
    Cell::new(&amount).short(&amount)
}

pub async fn one(app: &mut App, id: Id<Req>) -> Done {
    let account = app.account().await?;
    let receipt = account.receipt(id).await.map_err(|error| {
        if error.is(Code::NotFound) {
            return Failure::failed("not_found", format!("There is no request {id}."))
                .todo("See them all: blance requests");
        }
        error.into()
    })?;
    if app.out.json {
        return app.out.as_json(&receipt);
    }
    let when = app.when(&account).await?;
    let row = &receipt.request;
    let paint = app.out.paint;
    let price = match row.state {
        RequestState::Running => format!("{} held", rp(row.held_idr_micro)),
        RequestState::Failed | RequestState::Lost => "Not charged".to_owned(),
        _ => rp_exact(row.cost_idr_micro),
    };
    let word = request_state(row.state);
    app.out.line(&format!("{}  {}", paint.ink(Ink::Strong, &price), paint.ink(word.ink, word.word)))?;
    if let Some(code) = row.error_code.as_deref().filter(|_| row.state == RequestState::Failed) {
        app.out.sentence(Ink::Stop, &format!("{} ({code}).", cause(code)))?;
    }
    if row.estimated {
        app.out.sentence(Ink::Quiet, "The model's maker sent no final numbers, so the tokens are counted by us.")?;
    }
    app.out.line("")?;
    let mut table = facts();
    let mut fact = |name: &str, text: String| table.row(vec![quiet(name), Cell::new(text)]);
    fact("When", when.exactly(row.at));
    fact("Model", row.model.clone());
    fact("Key", row.key_name.clone());
    fact("Endpoint", format!("{}{}", row.endpoint.path(), if row.streamed { ", streamed" } else { "" }));
    if let Some(first) = row.first_token_ms {
        fact("First token", seconds(first));
    }
    if let Some(total) = row.total_ms {
        fact("Whole answer", duration(total));
    }
    limits(&receipt, &mut fact);
    fact("Number", row.id.to_string());
    app.out.table(&table)?;
    if receipt.lines.is_empty() {
        return Ok(());
    }
    app.out.line("")?;
    let sums = arithmetic(&receipt);
    app.out.table(&sums)
}

fn limits(receipt: &Receipt, fact: &mut impl FnMut(&str, String)) {
    if let (Some(asked), Some(sent)) = (receipt.limit_asked, receipt.limit_sent)
        && sent < asked
    {
        fact("Longest answer", format!("{} tokens instead of {}, so that it could be paid", count(sent), count(asked)));
    }
    if let Some(reason) = &receipt.stop_reason {
        let words = match reason.as_str() {
            "end_turn" | "stop" | "stop_sequence" => "The model was finished".to_owned(),
            "max_tokens" | "length" => "The longest allowed answer was reached".to_owned(),
            other => other.to_owned(),
        };
        fact("End", words);
    }
}

fn arithmetic(receipt: &Receipt) -> Table {
    let mut table = Table::new(vec![
        Column::new("TOKENS"),
        Column::new("NUMBER").right(),
        Column::new("PRICE FOR 1.000.000").right().leave_out(1),
        Column::new("COST").right(),
    ]);
    for line in &receipt.lines {
        let name = match line.kind {
            LineKind::Input => "Input",
            LineKind::CacheWrite5m => "Written to the cache, 5 minutes",
            LineKind::CacheWrite1h => "Written to the cache, 1 hour",
            LineKind::CacheRead => "Read from the cache",
            LineKind::Output => "Output",
            LineKind::Request => "The request",
            LineKind::Parts => "Parts with a price of their own",
            LineKind::NotCharged => "Not charged",
        };
        let (number, price) = if matches!(line.kind, LineKind::Request | LineKind::Parts | LineKind::NotCharged) {
            (String::new(), String::new())
        } else {
            (count(line.tokens), rate(line.rate_idr_per_mtok))
        };
        table.row(vec![Cell::new(name), Cell::new(number), Cell::new(price), Cell::new(rp_exact(line.cost_idr_micro))]);
    }
    let mut sum = |name: &str, amount| {
        table.row(vec![quiet(name), Cell::default(), Cell::default(), Cell::new(rp_exact(amount)).ink(Ink::Quiet)]);
    };
    if receipt.request.state != RequestState::Running {
        sum("Held at the beginning", receipt.held_first_idr_micro);
        sum("Returned", receipt.returned_idr_micro);
    }
    table
}
