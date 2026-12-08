#![forbid(unsafe_code)]
//! SigmaOS-pyalpm — ALPM package database CLI.
//!
//! Commands:
//!   sync [db-dir]              Mark db synced / load desc files from dir
//!   add <name> <version> [desc] [dep,dep]   Add a package record
//!   install <name> [--deps]    Install (optionally with dependencies)
//!   remove <name>
//!   list [--installed|--available]
//!   info <name>
//!   search <substring>
//!   stats
//!
//! State persists to --store <path>, $SIGMAOS_PYALPM_STORE, or
//! $XDG_STATE_HOME/sigmaos/pyalpm/db.json (fallback ~/.local/state/...).

use std::path::PathBuf;
use std::process::ExitCode;

use sigmaos_pyalpm::{AlpmDatabase, Package};

fn fail(msg: impl std::fmt::Display) -> ExitCode {
    eprintln!("pyalpm: {msg}");
    ExitCode::FAILURE
}

fn usage() -> ! {
    eprintln!(
        "usage: sigmaos-pyalpm [--store <path>] <command> [args]\n\
         commands:\n\
         \x20 sync [db-dir]\n\
         \x20 add <name> <version> [desc] [dep,dep,...]\n\
         \x20 install <name> [--deps]\n\
         \x20 remove <name>\n\
         \x20 list [--installed|--available]\n\
         \x20 info <name>\n\
         \x20 search <substring>\n\
         \x20 stats"
    );
    std::process::exit(2);
}

fn store_path(args: &[String]) -> Result<(PathBuf, usize), ExitCode> {
    if args.first().map(String::as_str) == Some("--store") {
        if let Some(p) = args.get(1) {
            return Ok((PathBuf::from(p), 2));
        }
        return Err(fail("--store requires a path"));
    }
    if let Ok(p) = std::env::var("SIGMAOS_PYALPM_STORE") {
        return Ok((PathBuf::from(p), 0));
    }
    let base = std::env::var("XDG_STATE_HOME")
        .map(PathBuf::from)
        .or_else(|_| std::env::var("HOME").map(|h| PathBuf::from(h).join(".local/state")))
        .unwrap_or_else(|_| PathBuf::from("/tmp"));
    Ok((base.join("sigmaos/pyalpm/db.json"), 0))
}

fn load(path: &std::path::Path) -> Result<AlpmDatabase, ExitCode> {
    if path.exists() {
        AlpmDatabase::load_from(path).map_err(|e| fail(format!("load: {e}")))
    } else {
        Ok(AlpmDatabase::new())
    }
}

fn save(db: &AlpmDatabase, path: &std::path::Path) -> Result<(), ExitCode> {
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    db.save_to(path).map_err(|e| fail(format!("save: {e}")))
}

fn print_pkg(p: &Package) {
    let state = if p.installed {
        "installed"
    } else {
        "available"
    };
    println!(
        "{:<20} {:<12} {:<12} {}",
        p.name, p.version, state, p.description
    );
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.is_empty() {
        usage();
    }
    let (store, off) = match store_path(&args) {
        Ok(v) => v,
        Err(c) => return c,
    };
    let rest = &args[off..];
    if rest.is_empty() {
        usage();
    }
    let mut db = match load(&store) {
        Ok(d) => d,
        Err(c) => return c,
    };

    let mut dirty = false;
    let code = match rest[0].as_str() {
        "sync" => {
            if let Some(dir) = rest.get(1) {
                let n = db.load_sync_dir(std::path::Path::new(dir));
                println!("loaded {n} package(s) from {dir}");
            }
            if let Err(e) = db.sync() {
                return fail(e);
            }
            dirty = true;
            println!("database synced ({} packages)", db.len());
            ExitCode::SUCCESS
        }
        "add" => {
            let (Some(name), Some(ver)) = (rest.get(1), rest.get(2)) else {
                usage()
            };
            let desc = rest.get(3).cloned().unwrap_or_default();
            let deps = rest
                .get(4)
                .map(|d| d.split(',').map(|s| s.trim().to_string()).collect())
                .unwrap_or_default();
            db.add_package(
                Package::new(name, ver)
                    .with_description(desc)
                    .with_dependencies(deps),
            );
            dirty = true;
            println!("added {name}");
            ExitCode::SUCCESS
        }
        "install" => {
            let Some(name) = rest.get(1) else { usage() };
            let with_deps = rest.iter().any(|a| a == "--deps");
            let r = if with_deps {
                db.install_with_deps(name).map(|v| {
                    println!("installed: {}", v.join(", "));
                })
            } else {
                db.install(name).map(|_| println!("installed {name}"))
            };
            match r {
                Ok(()) => {
                    dirty = true;
                    ExitCode::SUCCESS
                }
                Err(e) => fail(e),
            }
        }
        "remove" => {
            let Some(name) = rest.get(1) else { usage() };
            match db.remove(name) {
                Ok(()) => {
                    dirty = true;
                    println!("removed {name}");
                    ExitCode::SUCCESS
                }
                Err(e) => fail(e),
            }
        }
        "list" => {
            let filter = rest.get(1).map(String::as_str);
            for p in db.packages() {
                let show = match filter {
                    Some("--installed") => p.installed,
                    Some("--available") => !p.installed,
                    _ => true,
                };
                if show {
                    print_pkg(p);
                }
            }
            ExitCode::SUCCESS
        }
        "info" => {
            let Some(name) = rest.get(1) else { usage() };
            match db.get_package(name) {
                Ok(p) => {
                    println!("name:         {}", p.name);
                    println!("version:      {}", p.version);
                    println!("description:  {}", p.description);
                    println!("installed:    {}", p.installed);
                    println!("dependencies: {}", p.dependencies.join(", "));
                    ExitCode::SUCCESS
                }
                Err(e) => fail(e),
            }
        }
        "search" => {
            let Some(q) = rest.get(1) else { usage() };
            let q = q.to_lowercase();
            for p in db.packages() {
                if p.name.to_lowercase().contains(&q) || p.description.to_lowercase().contains(&q) {
                    print_pkg(p);
                }
            }
            ExitCode::SUCCESS
        }
        "stats" => {
            let total = db.len();
            let installed = db.list_installed().len();
            println!("packages:  {total}");
            println!("installed: {installed}");
            println!("synced:    {}", db.is_synced());
            ExitCode::SUCCESS
        }
        _ => usage(),
    };

    if dirty {
        if let Err(c) = save(&db, &store) {
            return c;
        }
    }
    code
}
