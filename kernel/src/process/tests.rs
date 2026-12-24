use super::*;

fn table() -> Table {
    Table::new(100, Limit::new(10, 2, 10).unwrap()).unwrap()
}
fn make(t: &mut Table) -> Id {
    t.create(1, 2, 45, |_| true).unwrap()
}
fn run(t: &mut Table, id: Id, start: u64, end: u64, stop: ProcessStop) -> Result<Receipt, Error> {
    let mut times = [start, end].into_iter();
    t.run(id, || times.next().unwrap(), |_, _, _| stop)
}

#[test]
fn handoff_requires_a_valid_clock_and_successful_scrubbing() {
    let mut t = table();
    assert!(t.is_drained());
    let id = make(&mut t);
    assert!(!t.is_drained());
    t.revoke(id).unwrap();
    assert_eq!(t.reclaim(id, |_| false), Err(Error::Platform));
    assert!(!t.is_drained());
    t.reclaim(id, |_| true).unwrap();
    assert!(t.is_drained());
    let id = make(&mut t);
    assert_eq!(
        run(&mut t, id, 101, 100, ProcessStop::Preempted),
        Err(Error::Clock)
    );
    t.reclaim(id, |_| true).unwrap();
    assert!(!t.is_drained());
}

#[test]
fn entry_validation_and_capacity_precede_mapping() {
    let mut t = table();
    for (entry, size) in [(0, 0), (0, 257), (2, 2), (usize::MAX, 1)] {
        assert_eq!(t.create(entry, size, 0, |_| panic!()), Err(Error::Bounds));
    }
    assert_eq!(t.create(0, 1, 0, |_| false), Err(Error::Platform));
    let ids = [make(&mut t), make(&mut t), make(&mut t)];
    assert_eq!(ids.map(Id::slot), [0, 1, 2]);
    assert_eq!(t.create(0, 1, 1, |_| panic!()), Err(Error::Capacity));
    let foreign = make(&mut table());
    assert_eq!(t.revoke(foreign), Err(Error::Stale));
    t.slots[0].generation = u64::MAX;
    t.slots[0].phase = Phase::Free;
    assert_eq!(t.create(0, 1, 1, |_| panic!()), Err(Error::Capacity));
}

#[test]
fn preempt_and_block_do_not_regenerate_the_initial_entry() {
    let mut t = table();
    let id = make(&mut t);
    let mut clock = 101..;
    let first = t
        .run(
            id,
            || clock.next().unwrap(),
            |slot, entry, irq| {
                assert_eq!((slot, entry, irq), (0, Some((16, 45)), 2));
                ProcessStop::Preempted
            },
        )
        .unwrap();
    assert_eq!(first.remaining, 19);
    assert_eq!(t.wake(id), Err(Error::State));
    assert_eq!(t.reclaim(id, |_| panic!()), Err(Error::State));
    let mut clock = 103..;
    t.run(
        id,
        || clock.next().unwrap(),
        |_, entry, _| {
            assert_eq!(entry, None);
            ProcessStop::Blocked(46)
        },
    )
    .unwrap();
    assert_eq!(
        t.run(id, || panic!(), |_, _, _| panic!()),
        Err(Error::State)
    );
    t.wake(id).unwrap();
    assert_eq!(t.wake(id), Err(Error::State));
    let mut clock = 105..;
    let r = t
        .run(
            id,
            || clock.next().unwrap(),
            |_, entry, _| {
                assert_eq!(entry, None);
                ProcessStop::Exited(47)
            },
        )
        .unwrap();
    assert_eq!(r.remaining, 17);
    assert_eq!(t.inspect(id).unwrap().charged, 3);
    assert_eq!(t.reclaim(id, |_| false), Err(Error::Platform));
    assert_eq!(t.inspect(id).unwrap().phase, Phase::Exited);
    t.reclaim(id, |_| true).unwrap();
    assert_eq!(t.inspect(id), Err(Error::Stale));
}

#[test]
fn replacing_or_waking_cannot_mint_time() {
    let mut t = table();
    let a = make(&mut t);
    let b = make(&mut t);
    let r = run(&mut t, a, 100, 123, ProcessStop::Blocked(7)).unwrap();
    assert_eq!((r.overshoot, r.remaining), (3, 0));
    t.wake(a).unwrap();
    assert_eq!(t.run(a, || 124, |_, _, _| panic!()), Err(Error::Budget));
    t.revoke(a).unwrap();
    t.reclaim(a, |_| true).unwrap();
    let c = make(&mut t);
    assert_eq!(a.slot(), c.slot());
    assert_eq!(a.generation() + 1, c.generation());
    assert_eq!(t.wake(a), Err(Error::Stale));
    assert_eq!(t.run(c, || 150, |_, _, _| panic!()), Err(Error::Budget));
    assert_eq!(
        run(&mut t, b, 150, 152, ProcessStop::Exited(8))
            .unwrap()
            .remaining,
        18
    );
    assert_eq!(t.run(c, || 199, |_, _, _| panic!()), Err(Error::Budget));
    assert_eq!(
        run(&mut t, c, 200, 201, ProcessStop::Preempted)
            .unwrap()
            .remaining,
        19
    );
}

#[test]
fn boundary_overlap_is_debited_and_large_skips_keep_origin() {
    let mut t = table();
    let a = make(&mut t);
    let r = run(&mut t, a, 199, 206, ProcessStop::Preempted).unwrap();
    assert_eq!((r.allowance, r.overshoot, r.remaining), (1, 6, 14));
    let r = run(&mut t, a, 206, 220, ProcessStop::Preempted).unwrap();
    assert_eq!(r.remaining, 0);
    let r = run(
        &mut t,
        a,
        u64::MAX - 3,
        u64::MAX - 2,
        ProcessStop::Unavailable,
    )
    .unwrap();
    assert_eq!(r.remaining, 19);
    let snapshot = t.inspect(a).unwrap();
    assert_eq!(snapshot.period_start % 100, 0);
    assert_eq!(snapshot.phase, Phase::Faulted);
}

#[test]
fn missing_or_regressed_clock_withholds_further_execution() {
    for (begin, end) in [(99, 100), (101, 101), (101, 100)] {
        let mut t = table();
        let a = make(&mut t);
        let b = make(&mut t);
        assert_eq!(
            run(&mut t, a, begin, end, ProcessStop::Preempted),
            Err(Error::Clock)
        );
        assert_eq!(t.run(b, || 120, |_, _, _| panic!()), Err(Error::Clock));
    }
    for (irq, q, p) in [(0, 1, 1), (1, 0, 1), (1, 2, 1), (u64::MAX, 1, 2)] {
        assert_eq!(Limit::new(irq, q, p), Err(Error::Bounds));
    }
}

#[test]
fn repeated_fault_or_exit_releases_only_after_scrubbing() {
    let mut t = table();
    let mut old = None;
    for i in 1..=1000 {
        let id = make(&mut t);
        if let Some(stale) = old {
            assert_eq!(t.revoke(stale), Err(Error::Stale));
            assert_eq!(t.reclaim(stale, |_| panic!()), Err(Error::Stale));
        }
        assert_eq!(id.generation(), i);
        let stop = if i % 2 == 0 {
            ProcessStop::Fault {
                code: 3,
                address: 9,
            }
        } else {
            ProcessStop::Exited(i)
        };
        assert_eq!(
            run(&mut t, id, i * 100, i * 100 + 1, stop).unwrap().stop,
            stop
        );
        assert_eq!(t.revoke(id), Err(Error::State));
        t.reclaim(id, |_| true).unwrap();
        old = Some(id);
    }
}
