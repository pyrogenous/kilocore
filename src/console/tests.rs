use super::*;
use crate::world::World;

fn hub(c: HubCommand) -> Result<Option<Command>, String> {
    Ok(Some(Command::Hub(c)))
}

#[test]
fn commands_parse_with_and_without_slash() {
    let steve = || "Steve".to_owned();
    for (line, want) in [
        ("op Steve", hub(HubCommand::Op(steve()))),
        ("deop Steve", hub(HubCommand::Deop(steve()))),
        (
            "gamemode creative Steve",
            hub(HubCommand::GameMode(GameMode::Creative, steve())),
        ),
        (
            "say hello  /everyone",
            hub(HubCommand::Say("hello  /everyone".into())),
        ),
        ("list", hub(HubCommand::List)),
        ("kick Steve", hub(HubCommand::Kick(steve(), None))),
        (
            "kick Steve be nice",
            hub(HubCommand::Kick(steve(), Some("be nice".into()))),
        ),
        ("status", Ok(Some(Command::Status))),
        ("stats", Ok(Some(Command::Status))),
        ("help", Ok(Some(Command::Help))),
        ("stop", Ok(Some(Command::Stop))),
        ("exit", Ok(Some(Command::Stop))),
    ] {
        assert_eq!(parse(line), want, "{line}");
        assert_eq!(parse(&format!("/{line}")), want, "/{line}");
        assert_eq!(parse(&format!("\u{feff}  {line} \r\n")), want, "{line}");
    }
    assert_eq!(parse("op   Steve"), parse("op\tSteve"));
    for blank in ["", " ", "\r\n", "\u{1b}"] {
        assert_eq!(parse(blank), Ok(None));
    }
}

#[test]
fn bad_arguments_get_a_hint() {
    for (line, hint) in [
        ("op", "Usage: op <player>"),
        ("/op", "Usage: op <player>"),
        ("op two names", "Usage: op <player>"),
        ("op name_that_is_too_long", "Usage: op <player>"),
        ("deop §4", "Usage: deop <player>"),
        ("say  ", "Usage: say <message>"),
        ("kick", "Usage: kick <player> [reason]"),
        ("stop now", "Usage: stop"),
        ("list all", "Usage: list"),
    ] {
        assert_eq!(parse(line), Err(hint.into()), "{line}");
    }
    // The console is no player, so it has to name one.
    for line in [
        "gamemode",
        "gamemode creative",
        "gamemode flying Steve",
        "gamemode creative Steve Alex",
    ] {
        assert!(parse(line).unwrap_err().starts_with("Usage: gamemode "));
    }
    for line in ["/", "//op Steve", "Stop", "\u{1b}[Ahelp", "ünï cödé"] {
        let hint = parse(line).unwrap_err();
        assert!(hint.starts_with("Unknown command"), "{line}: {hint}");
        assert!(!hint.contains('\u{1b}'));
    }
}

fn players() -> Arc<Players> {
    Arc::new(Players::new(20, None, 2, World::flat(), &[]))
}

/// What the console answers when stdin holds this and then ends.
fn answers(input: &[u8]) -> (End, String) {
    let mut out = Vec::new();
    let end = run(input, &mut out, &players(), Instant::now()).unwrap();
    (end, String::from_utf8(out).unwrap())
}

#[test]
fn end_of_input_is_not_a_stop() {
    assert_eq!(answers(b""), (End::Eof, String::new()));
    let (end, out) = answers(b"\n\nnonsense\nhelp");
    assert_eq!(end, End::Eof);
    assert_eq!(
        out,
        format!("Unknown command \"nonsense\". Type help for a list.\n{HELP}\n")
    );
    // Nothing after it is read.
    assert_eq!(answers(b"/stop\nhelp\n"), (End::Stop, String::new()));
}

#[test]
fn garbage_on_stdin_is_survived() {
    let mut input = vec![b'x'; 100_000];
    input.extend(b"\n\xff\xfe\0\nop\n");
    let (end, out) = answers(&input);
    assert_eq!(end, End::Eof);
    let lines: Vec<_> = out.lines().collect();
    assert_eq!(lines[0], "This line is too long.");
    assert!(lines[1].starts_with("Unknown command"));
    assert_eq!(lines[2..], ["Usage: op <player>"]);
}

#[test]
fn a_closed_stdout_is_survived() {
    struct Closed;
    impl Write for Closed {
        fn write(&mut self, _: &[u8]) -> io::Result<usize> {
            Err(io::ErrorKind::BrokenPipe.into())
        }
        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }
    let end = run(&b"help\nstop"[..], Closed, &players(), Instant::now());
    assert_eq!(end.unwrap(), End::Stop);
}

#[test]
fn status_line() {
    let p = players();
    let text = status(&p, Instant::now());
    assert!(text.starts_with("Up for 00:00:0"), "{text}");
    assert!(text.ends_with(", chunks: 0, players: 0 of 20"), "{text}");
    if cfg!(any(windows, target_os = "linux", target_os = "macos")) {
        assert!(rss().unwrap() > 1_000_000);
    }
}

#[tokio::test]
async fn the_hub_answers_the_console() {
    let p = players();
    tokio::spawn(p.clone().run());
    let out = tokio::task::spawn_blocking(move || {
        let mut out = Vec::new();
        let input = &b"list\nkick Steve\ndeop Steve\nop Steve\nop steve\n"[..];
        run(input, &mut out, &p, Instant::now()).unwrap();
        String::from_utf8(out).unwrap()
    });
    assert_eq!(
        out.await.unwrap().lines().collect::<Vec<_>>(),
        [
            "0 of 20 players online",
            "No player called Steve is online.",
            "Steve is not an operator.",
            "steve is already an operator."
        ]
    );
}
