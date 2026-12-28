use anyhow::Context;
use anyhow::{bail, ensure, Result};
use clap::{Parser, Subcommand};
use serde_json::{json, Value};
use std::process::Command;
use std::{
    io::{self, BufRead, Write},
    sync::{
        atomic::{AtomicBool, Ordering},
        mpsc, Arc,
    },
    time::Duration,
};
mod linux;
#[derive(Parser)]
#[command(
    version,
    about = "Unofficial local ACP wrapper for Bionic Desktop (CLI and ACP over stdio)"
)]
struct Args {
    /// Model ID or name
    #[arg(short, long, global = true)]
    model: Option<String>,
    /// Continue the visible conversation
    #[arg(long, global = true)]
    current: bool,
    #[command(subcommand)]
    cmd: Option<Cmd>,
}
#[derive(Subcommand)]
enum Cmd {
    Start,
    Stop,
    Status,
    Inspect,
    Models,
    Last,
    Select,
    Ask {
        prompt: Option<String>,
    },
    Acp,
    #[command(hide = true)]
    Host,
}
fn main() -> Result<()> {
    let args = Args::parse();
    linux::run(args)
}
mod protocol;
