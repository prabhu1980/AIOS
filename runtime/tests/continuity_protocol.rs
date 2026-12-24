//! The pre-extraction service at f852e7d defines the normal console protocol.
//! These examples use only public entry points, including the foreground clock.
use aios_kernel::Kernel;
use aios_runtime::continuity::Service;

fn transcript(frames: &[&str]) -> String {
    let mut k = Kernel::new();
    let mut service = Service::start(&mut k).unwrap();
    let mut out = String::new();
    for (i, bytes) in frames.iter().enumerate() {
        let mut it = bytes.bytes();
        service
            .pulse(&mut k, i as u64 + 1, || it.next(), &mut out)
            .unwrap();
        assert!(it.next().is_none());
    }
    out
}

#[test]
fn identical_inputs_have_independent_decisions_and_distinct_receipts() {
    let out = transcript(&["B0000", "0007\n", "P00000007\r", "Q00000007\n", "?\n"]);
    assert_eq!(out, concat!(
        "REPLY lane=P input=7 output=9 seq=2 decision=2 gen=1 sent=2 recv=3 tick=2\n",
        "REPLY lane=Q input=7 output=8 seq=1 decision=1 gen=1 sent=1 recv=4 tick=2\n",
        "REPLY lane=P input=7 output=9 seq=3 decision=3 gen=1 sent=5 recv=6 tick=3\n",
        "REPLY lane=Q input=7 output=8 seq=4 decision=4 gen=1 sent=7 recv=8 tick=4\n",
        "STATUS tick=5 paused=0 holders=3 caps=3 streams=0 queued=0 outstanding=0 credits=60 completed=4 ",
        "quiet=1 wakes=5 gen=1 reason=ok missed=0 focus=0 origin=0 captured=0 late=0 max_batch=0 lost=0 ",
        "clock=fixture failed=0 frames=0 pinned=0\n",
    ));
}

#[test]
fn stop_preempts_every_partial_request_and_discards_trailing_resume() {
    let request = "Qfffe0001";
    for n in 0..=request.len() {
        let s = transcript(&[
            &request[..n],
            "!",
            "R\n",
            "B00000000\n",
            "C\n",
            "R\n",
            "Q00000000\n",
        ]);
        assert_eq!(
            s,
            concat!(
                "STOPPED\nPAUSED\nCANCELLED pending=0 issued=0\nRESUMED\n",
                "REPLY lane=Q input=0 output=1 seq=1 decision=1 gen=1 sent=1 recv=2 tick=7\n"
            )
        );
    }
}

#[test]
#[cfg(not(feature = "diagnostics"))]
fn normal_profile_does_not_run_diagnostic_commands() {
    let s = transcript(&[
        "X\n",
        "T00000001\n",
        "F\n",
        "F00000001\n",
        "X00000001\n",
        "Q0000000a\n",
    ]);
    assert_eq!(
        s,
        concat!(
            "REJECTED\nREJECTED\nREJECTED\nREJECTED\nREJECTED\n",
            "REPLY lane=Q input=10 output=11 seq=1 decision=1 gen=1 sent=1 recv=2 tick=6\n"
        )
    );
}

#[test]
fn a_buffered_suffix_cannot_undo_stop_or_create_an_extra_receipt() {
    let input = b"Q00000001\r\nQab!R\r\n?\nR\nB00000001\n?\n";
    for split in 0..=input.len() {
        let mut k = Kernel::new();
        let mut service = Service::start(&mut k).unwrap();
        let mut out = String::new();
        let mut consumed = 0;
        for tick in 1..=input.len() {
            let available = if tick == 1 { split } else { input.len() };
            service
                .pulse(
                    &mut k,
                    tick as u64,
                    || {
                        let byte = input[..available].get(consumed).copied()?;
                        consumed += 1;
                        Some(byte)
                    },
                    &mut out,
                )
                .unwrap();
            if consumed == input.len() {
                break;
            }
        }
        assert_eq!(consumed, input.len());
        let lines: Vec<_> = out.lines().collect();
        assert_eq!(lines.len(), 7, "split {split}: {out}");
        assert!(lines[0].starts_with("REPLY lane=Q input=1 output=2 seq=1 decision=1 "));
        assert_eq!(lines[1], "STOPPED");
        assert!(lines[2].starts_with("STATUS ") && lines[2].contains(" paused=1 "));
        assert_eq!(lines[3], "RESUMED");
        assert!(lines[4].starts_with("REPLY lane=P input=1 output=3 seq=3 decision=3 "));
        assert!(lines[5].starts_with("REPLY lane=Q input=1 output=2 seq=2 decision=2 "));
        for field in [
            "STATUS ",
            " paused=0 ",
            " queued=0 outstanding=0 ",
            " completed=3 ",
            " failed=0 ",
        ] {
            assert!(lines[6].contains(field), "split {split}: {out}");
        }
    }
}
