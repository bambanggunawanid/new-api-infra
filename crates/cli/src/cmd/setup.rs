use blance_client::Site;
use blance_client::setup::{
    DiffLine, Edit, Facts, Missing, Picks, Plan, SetupError, Side, Steps, TakenBack, Tool, Undone, find, find_program,
    key_to_come, missing, plan, undo,
};
use blance_common::Secret;
use blance_money::Micros;
use serde_json::json;

use super::account::quiet;
use super::tool_key::{Made, Wish};
use crate::app::{App, Payer};
use crate::args::Setup;
use crate::fail::{Done, Failure};
use crate::screen::paint::{Ink, Paint};
use crate::screen::table::{Cell, Column, Table};
use crate::screen::text::meant;

/// Below this one long answer of a tool would hold most of what is there.
const SMALL: Micros = Micros::rupiah(100_000);
/// Below this width the list has no room for the commands.
const NARROW: usize = 64;

/// Reads the name of a tool. `able` are those that the command is for.
pub fn tool(name: &str, able: &[Tool]) -> Done<Tool> {
    Tool::parse(name).ok_or_else(|| {
        let near = meant(name, able.iter().map(|tool| tool.id()));
        let all = able.iter().map(|tool| tool.id()).collect::<Vec<_>>().join(", ");
        let todo = near.map_or_else(|| format!("The tools are: {all}"), |near| format!("Did you mean {near}?"));
        Failure::usage(format!("There is no tool \"{}\".", blance_client::one_line(name))).todo(todo)
    })
}

/// Our address for model requests, as the sign-in knows it. It is how entries of ours are recognised.
async fn our_address(app: &App) -> Option<String> {
    app.credential().await.ok().flatten().map(|credential| credential.api.to_string())
}

/// The tools whose settings have entries of ours, with their files.
pub async fn set_up(app: &App) -> Vec<(Tool, String)> {
    let api = our_address(app).await;
    let found = Tool::ALL.into_iter().map(|tool| find(tool, &app.vars, &app.places, api.as_deref()));
    let ours = found.filter(|found| found.set_up);
    ours.map(|found| (found.tool, found.settings.map(|path| app.places.short(&path)).unwrap_or_default())).collect()
}

/// One call of `blance setup TOOL`.
struct Job {
    tool: Tool,
    payer: Payer,
    /// Our name in the settings.
    service: String,
    /// `--print`
    print: bool,
    /// The customer named the model.
    named: bool,
}

pub async fn setup(app: &mut App, args: Setup) -> Done {
    let Some(name) = &args.tool else { return list(app).await };
    let tool = tool(name, &Tool::ALL)?;
    if args.undo {
        return take_back(app, tool).await;
    }
    let payer = app.payer().await?;
    let site = app.site().await?;
    site.need_current()?;
    app.same_address(&site).await?;
    let wish = match args.cap {
        Some(cap) => Wish::find(app, &payer, tool, cap).await?,
        None => Wish::AsItIs,
    };
    // A key is made only after the yes. Until then something stands in its place.
    let key = if wish.is_new() {
        key_to_come()
    } else {
        key_for(app, tool.id()).await?.ok_or(blance_client::Error::NotSignedIn)?
    };
    let named = args.model.is_some();
    let facts = facts(app, &payer, &site, args.model, key).await?;
    let job = Job { tool, payer, service: facts.service.clone(), print: args.print, named };
    match plan(tool, &facts, &app.vars, &app.places)? {
        Plan::Edit(edit) => job.write(app, *edit, wish).await,
        Plan::Nothing(path) => {
            let path = app.places.short(&path);
            job.nothing(app, &path, wish).await
        }
        Plan::Steps(steps) => {
            if wish.says().is_some() && !job.fulfil(app, wish).await? {
                return Ok(());
            }
            tell_steps(app, &steps)
        }
    }
}

impl Job {
    /// Does what `--cap` wants when no file changes. `false`: the customer did not want it.
    async fn fulfil(&self, app: &mut App, wish: Wish) -> Done<bool> {
        let Some(says) = wish.says() else { return Ok(true) };
        app.out.say(&format!("{}: {says}", self.tool.name()))?;
        if self.print || !app.confirm("Do this?")? {
            app.out.say("Nothing was changed.")?;
            return Ok(self.print);
        }
        wish.fulfil(app, &self.payer, self.tool).await?;
        Ok(true)
    }

    async fn nothing(&self, app: &mut App, path: &str, wish: Wish) -> Done {
        let key_changes = wish.says().is_some();
        if key_changes && !self.fulfil(app, wish).await? {
            return Ok(());
        }
        if app.out.json {
            let changed = key_changes && !self.print;
            return app.out.as_json(&json!({"tool": self.tool.id(), "file": path, "changed": changed}));
        }
        app.out.say(&format!("{} is set up already: {path} says everything it needs.", self.tool.name()))?;
        match missing(self.tool, &self.service) {
            Some(Missing { line, .. }) => {
                app.out.say("If it does not have the key yet:")?;
                app.out.copy(&line)
            }
            None => Ok(()),
        }
    }

    async fn write(&self, app: &mut App, mut edit: Edit, wish: Wish) -> Done {
        let (name, id) = (self.tool.name(), self.tool.id());
        let head = format!("{name}: changes in {}", edit.shown);
        if self.print {
            return self.show(app, &edit, &wish, &head);
        }
        if !app.out.json {
            let lines = painted(app.out.paint_error, &edit.diff());
            app.out.say_in(Ink::Strong, &head)?;
            app.out.say_lines(&lines)?;
        }
        for warning in &edit.warnings {
            app.out.warn(warning)?;
        }
        if let Some(says) = wish.says() {
            app.out.say(&says)?;
        }
        if !app.confirm(&format!("Write this to {}?", edit.shown))? {
            return app.out.say("Nothing was written.");
        }
        let made = wish.fulfil(app, &self.payer, self.tool).await?;
        if let Some(Made { secret, .. }) = &made {
            edit.use_key(secret.clone());
        }
        let (shown, model) = (edit.shown.clone(), edit.model.clone());
        let applied = match (edit.apply(&*app.clock), made) {
            (Ok(applied), _) => applied,
            (Err(error), Some(made)) => return Err(made.take_back(app, &self.payer, self.tool, error.into()).await),
            (Err(error), None) => return Err(error.into()),
        };
        let copy = applied.copy.as_ref().map(|copy| app.places.short(copy));
        let missing = missing(self.tool, &self.service);
        if app.out.json {
            let still = missing.map(|missing| json!({"says": missing.says, "line": missing.line}));
            return app.out.as_json(
                &json!({"tool": id, "file": shown, "changed": true, "copy": copy, "model": model, "missing": still}),
            );
        }
        app.out.say(&match missing {
            Some(_) => format!("The settings of {name} are written."),
            None => format!("{name} now uses your credit."),
        })?;
        if let Some(model) = model.filter(|_| !self.named) {
            app.out.say(&format!("It uses {model}. Another one: blance setup {id} -m MODEL"))?;
        }
        if let Some(copy) = copy {
            app.out.say(&format!("The old file is kept as {copy}."))?;
        }
        app.out.say(&format!("Take it back: blance setup {id} --undo"))?;
        // What is still to do stands last, where it is seen.
        if let Some(Missing { says, line }) = missing {
            app.out.say("")?;
            app.out.warn(&says)?;
            app.out.copy(&line)?;
        }
        Ok(())
    }

    /// `--print`: the change is the result, so it goes where it can be piped or saved.
    fn show(&self, app: &mut App, edit: &Edit, wish: &Wish, head: &str) -> Done {
        let diff = edit.diff();
        if app.out.json {
            let lines = painted(Paint { depth: blance_tiles::cells::Depth::Plain, ..app.out.paint }, &diff);
            let key = wish.says();
            return app.out.as_json(
                &json!({"tool": self.tool.id(), "file": edit.shown, "changed": false, "change": lines, "key": key}),
            );
        }
        let paint = app.out.paint;
        app.out.line(&paint.ink(Ink::Strong, head))?;
        app.out.lines(&painted(paint, &diff))?;
        for warning in &edit.warnings {
            app.out.warn(warning)?;
        }
        if let Some(says) = wish.says() {
            app.out.say(&says)?;
        }
        app.out.say("Nothing was written.")
    }
}

/// Every tool with what is known about it.
async fn list(app: &mut App) -> Done {
    let api = our_address(app).await;
    let found: Vec<_> = Tool::ALL.into_iter().map(|tool| find(tool, &app.vars, &app.places, api.as_deref())).collect();
    if app.out.json {
        let data: Vec<_> = found
            .iter()
            .map(|f| json!({"tool": f.tool.id(), "name": f.tool.name(), "installed": f.installed, "set_up": f.set_up}))
            .collect();
        return app.out.as_json(&json!({ "data": data }));
    }
    let narrow = app.out.width().is_some_and(|width| width < NARROW);
    let mut columns = vec![Column::new(if narrow { "NAME" } else { "TOOL" }), Column::new("STATE")];
    if !narrow {
        columns.push(Column::new("SET UP WITH"));
    }
    let mut table = Table::new(columns);
    for f in &found {
        let (word, ink) = match (f.set_up, f.installed, f.tool.has_file()) {
            (true, ..) => ("Set up", Ink::Strong),
            (false, true, true) => ("Found here", Ink::Usual),
            (false, false, true) => ("Not found here", Ink::Quiet),
            (false, ..) => ("Shows the steps", Ink::Quiet),
        };
        let command = match f.set_up {
            true => format!("Take back: blance setup {} --undo", f.tool.id()),
            false => format!("blance setup {}", f.tool.id()),
        };
        let name = if narrow { f.tool.id() } else { f.tool.name() };
        table.row(vec![Cell::new(name), Cell::new(word).ink(ink), quiet(&command)]);
    }
    app.out.table(&table)?;
    if narrow {
        app.out.say("")?;
        app.out.say("Set one up: blance setup NAME\nTake it back: blance setup NAME --undo")?;
    }
    Ok(())
}

/// The key of a tool: its own if it has one, else the key of this computer.
pub async fn key_for(app: &App, name: &str) -> Done<Option<Secret<String>>> {
    let site = app.origin()?;
    let name = name.to_owned();
    let own = app.stored(move |c| c.tool(&site, &name)).await?;
    match own {
        Some(own) => Ok(Some(own.key)),
        None => Ok(app.credential().await?.map(|credential| credential.key).or_else(|| app.config.api_key())),
    }
}

/// What goes into the settings of a tool.
pub async fn facts(
    app: &mut App,
    payer: &Payer,
    site: &Site,
    wished: Option<String>,
    key: Secret<String>,
) -> Done<Facts> {
    let models = app.cards(payer, true).await?.list;
    if let Some(wish) = &wished {
        crate::talk::pick(&crate::app::Cards { list: models.clone(), priced: true }, Some(wish))?;
    }
    let mut facts = Facts::new(site, app.program.clone(), Picks { models, wished }, key);
    let same = |a: &std::path::Path| std::fs::canonicalize(a).ok();
    facts.program_on_path = find_program("blance", &app.vars).is_some_and(|found| same(&found) == same(&app.program));
    if let Some(account) = &payer.account {
        facts.small_balance = account.balance().await.is_ok_and(|balance| balance.free_idr_micro < SMALL);
    }
    Ok(facts)
}

fn painted(paint: Paint, diff: &[DiffLine]) -> Vec<String> {
    let line = |line: &DiffLine| match line.side {
        Side::Same => paint.ink(Ink::Quiet, &format!("    {}", line.text)),
        Side::Removed => paint.ink(Ink::Stop, &format!("  - {}", line.text)),
        Side::Added => paint.ink(Ink::Added, &format!("  + {}", line.text)),
        Side::Gap => paint.ink(Ink::Quiet, "    …"),
    };
    diff.iter().map(line).collect()
}

fn tell_steps(app: &mut App, steps: &Steps) -> Done {
    if app.out.json {
        return app.out.as_json(&json!({"tool": steps.tool.id(), "steps": steps.steps, "lines": steps.lines}));
    }
    app.out.line(&app.out.paint.ink(Ink::Strong, steps.tool.name()))?;
    let many = steps.steps.len() > 1;
    for (at, step) in steps.steps.iter().enumerate() {
        app.out.line(&if many { format!("{}. {step}", at + 1) } else { step.clone() })?;
    }
    if !steps.lines.is_empty() {
        app.out.line("")?;
        let paint = app.out.paint;
        let lines: Vec<String> = steps.lines.iter().map(|line| format!("  {}", paint.ink(Ink::Copy, line))).collect();
        app.out.lines(&lines)?;
    }
    app.out.line("")?;
    app.out.sentence(Ink::Usual, &format!("Print the key: blance token {}", steps.tool.id()))
}

/// One settings file that was taken back, for programs.
fn told(app: &App, file: &TakenBack) -> serde_json::Value {
    let (how, left, copy) = match &file.how {
        Undone::Exactly => ("as_before", &[][..], None),
        Undone::Deleted => ("deleted", &[][..], None),
        Undone::OurEntries { left } => ("entries_removed", left.as_slice(), None),
        Undone::Recognised { copy } => ("entries_removed", &[][..], Some(app.places.short(copy))),
    };
    json!({"file": file.shown, "undone": how, "left": left, "copy": copy})
}

async fn take_back(app: &mut App, tool: Tool) -> Done {
    let (site, name) = (app.origin()?, tool.name());
    let own = {
        let site = site.clone();
        app.stored(move |c| c.tool(&site, tool.id())).await?
    };
    let api = our_address(app).await;
    let done = match undo(tool, &app.vars, &app.places, api.as_deref(), &*app.clock) {
        Ok(done) => done,
        // Its key is something to take back, too.
        Err(SetupError::NotSetUp(_)) if own.is_some() => Vec::new(),
        Err(error) => return Err(error.into()),
    };
    app.stored(move |c| c.forget_tool(&site, tool.id())).await?;
    let key = own.and_then(|own| own.key_id);
    if app.out.json {
        let files: Vec<_> = done.iter().map(|file| told(app, file)).collect();
        return app.out.as_json(&json!({"tool": tool.id(), "files": files, "key_still_exists": key}));
    }
    if done.is_empty() {
        app.out.say(&format!("The key of {name} is forgotten here."))?;
    }
    for TakenBack { shown, how, .. } in &done {
        match how {
            Undone::Exactly => app.out.say(&format!("The settings of {name} in {shown} are as before."))?,
            Undone::Deleted => app.out.say(&format!("{name} had no file {shown} before, so it was removed."))?,
            Undone::OurEntries { left } => {
                app.out.say(&format!("Our entries are gone from {shown}. Your later changes stayed."))?;
                if !left.is_empty() {
                    app.out.warn(&format!("You have changed these since, so they stayed: {}", left.join(", ")))?;
                }
            }
            Undone::Recognised { copy } => {
                let copy = app.places.short(copy);
                app.out.say(&format!("Our entries are gone from {shown}. The old file is kept as {copy}."))?;
            }
        }
    }
    if let Some(id) = key {
        app.out.say(&format!("Its key still exists. Delete it: blance keys delete {id}"))?;
    }
    Ok(())
}
