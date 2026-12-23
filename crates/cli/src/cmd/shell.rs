use std::path::Path;

use clap_complete::env::Shells;

use crate::app::App;
use crate::args::Shell;
use crate::fail::{Done, Failure};

/// Prints the lines that make a shell ask this program for the next word.
pub fn completions(app: &mut App, shell: Shell) -> Done {
    let shells = Shells::builtins();
    let Some(writer) = shells.completer(shell.name()) else {
        return Err(Failure::usage("This shell is not known."));
    };
    let mut text = Vec::new();
    writer.write_registration("COMPLETE", "blance", "blance", "blance", &mut text)?;
    app.out.raw(&String::from_utf8_lossy(&text))?;
    if !app.out.term.output {
        return Ok(());
    }
    app.out.say(&format!("\n{}", how(shell)))
}

const fn how(shell: Shell) -> &'static str {
    match shell {
        Shell::Bash => "To have it in every shell, add to ~/.bashrc: source <(blance completions bash)",
        Shell::Zsh => "To have it in every shell, add to ~/.zshrc: source <(blance completions zsh)",
        Shell::Fish => "To keep it: blance completions fish > ~/.config/fish/completions/blance.fish",
        Shell::Powershell => {
            "To have it in every shell, add to $PROFILE: blance completions powershell | Out-String | Invoke-Expression"
        }
        Shell::Elvish => "To have it in every shell, add to rc.elv: eval (blance completions elvish | slurp)",
    }
}

/// The manual: to read at a terminal, as a manual page for a program, or the pages of all commands into a folder.
pub fn manual(app: &mut App, folder: Option<&Path>) -> Done {
    if let (None, Some(width)) = (folder, app.out.width()) {
        return app.out.raw(&crate::help::manual(app.out.colours(), width.min(100)));
    }
    let mut tree = crate::command();
    tree.build();
    let Some(folder) = folder else {
        let mut page = Vec::new();
        clap_mangen::Man::new(tree).render(&mut page)?;
        return app.out.raw(&tidy(&page));
    };
    let trouble = |error: std::io::Error| {
        Failure::failed(
            "file",
            format!("{} cannot be written: {}.", folder.display(), blance_client::one_line(&error.to_string())),
        )
    };
    std::fs::create_dir_all(folder).map_err(trouble)?;
    let mut number = 0;
    pages(&tree, "blance", folder, &mut number).map_err(trouble)?;
    if app.out.json {
        let folder = folder.display().to_string();
        return app.out.as_json(&serde_json::json!({"folder": folder, "pages": number}));
    }
    app.out.say(&format!("Wrote {number} pages to {}.", folder.display()))
}

/// The lists of variables and exit codes stay lists, under a name that says what they are.
fn tidy(page: &[u8]) -> String {
    let page = String::from_utf8_lossy(page).replace(".SH EXTRA\n", ".SH VARIABLES AND EXIT CODES\n.nf\n");
    if page.contains("\n.nf\n") { page.replace("\n.SH VERSION\n", "\n.fi\n.SH VERSION\n") } else { page }
}

fn pages(command: &clap::Command, name: &str, folder: &Path, number: &mut u32) -> std::io::Result<()> {
    let page = clap_mangen::Man::new(command.clone()).title(name.to_uppercase());
    let mut raw = Vec::new();
    page.render(&mut raw)?;
    std::fs::write(folder.join(format!("{name}.1")), tidy(&raw))?;
    *number += 1;
    for below in command.get_subcommands().filter(|c| c.get_name() != "help") {
        pages(below, &format!("{name}-{}", below.get_name()), folder, number)?;
    }
    Ok(())
}
