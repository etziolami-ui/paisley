//! An "engine" that does what each line of the plugin says, including things a real engine never would. It shows that
//! the sidecar and the browser don't depend on the engine behaving.

use paisley_wire::{receive, send, to_bytes, write_frame, FromPlugin, LocalCall, ToPlugin, MAX_FRAME};
use std::{
    io::{stdin, stdout, Write},
    process::exit,
    thread::sleep,
    time::Duration,
};

fn say(message: &FromPlugin) {
    if send(&mut stdout().lock(), message).is_err() {
        exit(0);
    }
}

fn main() {
    let Ok(Some(ToPlugin::Run(run))) = receive(&mut stdin().lock()) else {
        return;
    };
    let source = String::from_utf8(run.source).unwrap();
    for (number, line) in source.lines().skip(1).enumerate() {
        let (word, rest) = line.split_once(' ').unwrap_or((line, ""));
        let call = |name: &str, arguments: Vec<u8>| {
            say(&FromPlugin::Call(LocalCall { call: number as u32, name: name.into(), arguments }));
            say(&FromPlugin::Waiting);
            match receive(&mut stdin().lock()) {
                Ok(Some(ToPlugin::Answer(answer))) => match answer.outcome {
                    Ok(_) => say(&FromPlugin::Log("ok".into())),
                    Err(error) => say(&FromPlugin::Log(format!("{:?}: {}", error.code, error.message))),
                },
                _ => exit(0),
            }
        };
        match word {
            "block" => call("requests.block", to_bytes(&vec![rest.to_string()])),
            "call" => call(rest, Vec::new()),
            "garbled-call" => call("requests.block", vec![0xff; 3]),
            // Each fits in a message, and what says it was wrong wouldn't if it quoted all of it.
            "long-pattern" => call("requests.block", to_bytes(&vec!["\u{1}".repeat(MAX_FRAME / 5)])),
            "long-name" => call(&"x".repeat(MAX_FRAME - 30), Vec::new()),
            // Each fills a message to the top, so that passing it on takes more than a message holds.
            "full-call" => call(&"x".repeat(MAX_FRAME - 13), Vec::new()),
            "full-error" => {
                say(&FromPlugin::Threw("x".repeat(MAX_FRAME - 5)));
                return;
            }
            "pid" => say(&FromPlugin::Log(format!("pid {}", std::process::id()))),
            "environment" => say(&FromPlugin::Log(format!("{} variables", std::env::vars().count()))),
            "crash" => exit(3),
            "hog" => exit(paisley_wire::OUT_OF_MEMORY),
            "hang" => loop {
                sleep(Duration::from_secs(1));
            },
            "wait" => {
                say(&FromPlugin::Waiting);
                let _ = receive::<ToPlugin>(&mut stdin().lock());
                exit(0);
            }
            "garbage" => write_frame(&mut stdout().lock(), &[0xff; 9]).unwrap(),
            "huge" => {
                let _ = stdout().write_all(&u32::MAX.to_le_bytes());
                let _ = stdout().flush();
            }
            "finish-and-stay" => {
                say(&FromPlugin::Finished);
                loop {
                    sleep(Duration::from_secs(1));
                }
            }
            "flood" => loop {
                say(&FromPlugin::Log("x".repeat(1_000)));
            },
            _ => panic!("the fake engine doesn't know {word:?}"),
        }
    }
    say(&FromPlugin::Finished);
}
