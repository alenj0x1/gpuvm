//! Random sequences of what people and agents do to machines (create, start, pause, resume, power off, a machine that
//! stops by itself, delete, rename, isolation on or off, a start that fails at some step), checked step by step against
//! a reference model and the lifecycle's invariants. A failure shrinks to the shortest sequence that still fails.

use std::collections::{BTreeMap, BTreeSet};

use proptest::prelude::*;
use proptest::test_runner::{Config, RngSeed};
use proptest_state_machine::{prop_state_machine, ReferenceStateMachine, StateMachineTest};

use super::fake_platform::{self as fake, Api, Fault, SysState};
use super::lifecycle_tests::{env, invariants, Env};
use super::machine;

const NAMES: [&str; 3] = ["a", "b", "c"];
/// Steps of a start that every start from off reaches, whatever the network.
const START_FAULTS: [Api; 4] = [Api::GrantVmAccess, Api::CreateEndpoint, Api::CreateSystem, Api::StartSystem];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Power {
    Off,
    Running,
    Paused,
    /// Stopped by itself: its system holds the id (and its port) until GpuVM ends it.
    Stopped,
}

#[derive(Clone, Debug, Default)]
struct Model {
    machines: BTreeMap<String, (Power, bool)>,
    /// The most isolated machines that held a port at once: slots are reused, so never more slots than this.
    peak_isolated: usize,
}

impl Model {
    fn power(&self, name: &str) -> Option<Power> {
        self.machines.get(name).map(|m| m.0)
    }
    fn holding_isolated(&self) -> usize {
        self.machines.values().filter(|(p, iso)| *iso && *p != Power::Off).count()
    }
}

#[derive(Clone, Debug)]
enum Step {
    Create(&'static str, bool),
    Start(&'static str),
    FailingStart(&'static str, Api),
    Pause(&'static str),
    Resume(&'static str),
    PowerOff(&'static str),
    StopsByItself(&'static str),
    Delete(&'static str),
    Rename(&'static str, &'static str),
    SetIsolated(&'static str, bool),
}

struct Reference;

impl ReferenceStateMachine for Reference {
    type State = Model;
    type Transition = Step;

    fn init_state() -> BoxedStrategy<Model> {
        Just(Model::default()).boxed()
    }

    fn transitions(state: &Model) -> BoxedStrategy<Step> {
        let present: Vec<&'static str> = NAMES.iter().copied().filter(|n| state.machines.contains_key(*n)).collect();
        let absent: Vec<&'static str> = NAMES.iter().copied().filter(|n| !state.machines.contains_key(*n)).collect();
        let mut options: Vec<BoxedStrategy<Step>> = Vec::new();
        if !absent.is_empty() {
            options.push((proptest::sample::select(absent.clone()), any::<bool>()).prop_map(|(n, i)| Step::Create(n, i)).boxed());
        }
        if !present.is_empty() {
            let pick = || proptest::sample::select(present.clone());
            options.push(pick().prop_map(Step::Start).boxed());
            options.push(pick().prop_map(Step::Start).boxed());
            options.push((pick(), proptest::sample::select(START_FAULTS.to_vec())).prop_map(|(n, a)| Step::FailingStart(n, a)).boxed());
            options.push(pick().prop_map(Step::Pause).boxed());
            options.push(pick().prop_map(Step::Resume).boxed());
            options.push(pick().prop_map(Step::PowerOff).boxed());
            options.push(pick().prop_map(Step::StopsByItself).boxed());
            options.push(pick().prop_map(Step::Delete).boxed());
            options.push((pick(), any::<bool>()).prop_map(|(n, i)| Step::SetIsolated(n, i)).boxed());
            if !absent.is_empty() {
                options.push((pick(), proptest::sample::select(absent)).prop_map(|(a, b)| Step::Rename(a, b)).boxed());
            }
        }
        proptest::strategy::Union::new(options).boxed()
    }

    fn preconditions(state: &Model, step: &Step) -> bool {
        let on = |n: &str| matches!(state.power(n), Some(Power::Running | Power::Paused));
        match step {
            Step::Create(n, _) => state.power(n).is_none(),
            // From Stopped only failures after the new port is saved: earlier ones hit a known app bug
            // (lifecycle_tests::a_failed_start_after_the_machine_stopped_by_itself_forgets_its_deleted_port).
            Step::FailingStart(n, api) => match state.power(n) {
                Some(Power::Off) => true,
                Some(Power::Stopped) => matches!(api, Api::CreateSystem | Api::StartSystem),
                _ => false,
            },
            Step::StopsByItself(n) => on(n),
            // The record's isolation is what the next start gets: it is changed with the machine off (machine::set).
            Step::SetIsolated(n, _) => state.power(n).is_some() && !on(n),
            // Not from Stopped: a known app bug refuses it (lifecycle_tests::a_machine_shown_off_can_be_renamed).
            Step::Rename(a, b) => state.power(a).is_some_and(|p| p != Power::Stopped) && state.power(b).is_none(),
            Step::Start(n) | Step::Pause(n) | Step::Resume(n) | Step::PowerOff(n) | Step::Delete(n) => state.power(n).is_some(),
        }
    }

    fn apply(mut state: Model, step: &Step) -> Model {
        let set = |s: &mut Model, n: &str, p: Power| s.machines.get_mut(n).unwrap().0 = p;
        match *step {
            Step::Create(n, iso) => {
                state.machines.insert(n.into(), (Power::Off, iso));
            }
            Step::Start(n) => {
                if matches!(state.power(n), Some(Power::Off | Power::Stopped)) {
                    set(&mut state, n, Power::Running);
                }
            }
            Step::FailingStart(n, _) => {
                // A start that fails after its port was made held a slot for a moment: the slot stays, free.
                if state.machines[n].1 {
                    let others = state.machines.iter().filter(|(k, (p, iso))| k.as_str() != n && *iso && *p != Power::Off).count();
                    state.peak_isolated = state.peak_isolated.max(others + 1);
                }
                set(&mut state, n, Power::Off)
            }
            Step::Pause(n) => {
                if state.power(n) == Some(Power::Running) {
                    set(&mut state, n, Power::Paused);
                }
            }
            Step::Resume(n) => {
                if state.power(n) == Some(Power::Paused) {
                    set(&mut state, n, Power::Running);
                }
            }
            Step::PowerOff(n) => set(&mut state, n, Power::Off),
            Step::StopsByItself(n) => set(&mut state, n, Power::Stopped),
            Step::Delete(n) => {
                if matches!(state.power(n), Some(Power::Off | Power::Stopped)) {
                    state.machines.remove(n);
                }
            }
            Step::Rename(a, b) => {
                if state.power(a) == Some(Power::Off) {
                    let m = state.machines.remove(a).unwrap();
                    state.machines.insert(b.into(), m);
                }
            }
            Step::SetIsolated(n, iso) => state.machines.get_mut(n).unwrap().1 = iso,
        }
        state.peak_isolated = state.peak_isolated.max(state.holding_isolated());
        state
    }
}

struct Sut {
    env: Env,
    before: Model,
    /// System ids of deleted machines: none of them keeps access to any file.
    deleted: BTreeSet<String>,
}

impl StateMachineTest for Sut {
    type SystemUnderTest = Sut;
    type Reference = Reference;

    fn init_test(_: &Model) -> Sut {
        Sut { env: env(), before: Model::default(), deleted: BTreeSet::new() }
    }

    fn apply(mut sut: Sut, after: &Model, step: Step) -> Sut {
        let before = std::mem::replace(&mut sut.before, after.clone());
        let root = sut.env.root.clone();
        let load = |n: &str| machine::load(&root, n).unwrap();
        let was = |n: &str| before.power(n).unwrap_or(Power::Off);
        let expect = |what: String, ok: bool, r: Result<(), String>| match (ok, r) {
            (true, Err(e)) => panic!("{what} failed: {e}"),
            (false, Ok(())) => panic!("{what} succeeded"),
            _ => {}
        };
        match step {
            Step::Create(n, iso) => drop(sut.env.machine(n, iso)),
            Step::Start(n) => {
                let r = machine::start(&mut load(n)).map(drop);
                expect(format!("start {n}"), matches!(was(n), Power::Off | Power::Stopped), r);
            }
            Step::FailingStart(n, api) => {
                fake::fail(api, 1_000, Fault::Fail(0x80004005u32 as i32));
                let m = load(n);
                let r = machine::start(&mut load(n)).map(drop);
                fake::clear_faults();
                expect(format!("start {n} with {api:?} failing"), false, r);
                // The ended system lets go of its id a moment later; the next step comes after that (a rename right
                // away is refused: lifecycle_tests::a_machine_shown_off_can_be_renamed).
                fake::advance(std::time::Duration::from_secs(2));
                assert!(fake::grants_of(&m.system_id()).is_empty(), "a failed start of {n} left access behind");
            }
            Step::Pause(n) => expect(format!("pause {n}"), was(n) == Power::Running, machine::pause(&load(n), true)),
            Step::Resume(n) => expect(format!("resume {n}"), was(n) == Power::Paused, machine::pause(&load(n), false)),
            Step::PowerOff(n) => expect(format!("power off {n}"), true, machine::power_off(&mut load(n))),
            Step::StopsByItself(n) => fake::crash(&load(n).system_id()),
            Step::Delete(n) => {
                let m = load(n);
                let ok = matches!(was(n), Power::Off | Power::Stopped);
                expect(format!("delete {n}"), ok, machine::delete(&m));
                if ok {
                    sut.deleted.insert(m.system_id());
                }
            }
            Step::Rename(a, b) => expect(format!("rename {a} to {b}"), was(a) == Power::Off, machine::rename(&root, a, b).map(drop)),
            Step::SetIsolated(n, iso) => expect(format!("isolation of {n}"), true, machine::set(&mut load(n), None, None, None, Some(iso)).map(drop)),
        }
        sut
    }

    fn check_invariants(sut: &Sut, model: &Model) {
        invariants(&sut.env.root);
        let listed: Vec<String> = machine::list(&sut.env.root).into_iter().map(|m| m.name).collect::<BTreeSet<_>>().into_iter().collect();
        assert_eq!(listed, model.machines.keys().cloned().collect::<Vec<_>>(), "the machines on disk");
        for (name, (power, iso)) in &model.machines {
            let m = machine::load(&sut.env.root, name).unwrap();
            assert_eq!(m.isolated, *iso, "{name}'s isolation");
            let now = fake::system(&m.system_id()).filter(|s| !s.ending).map(|s| s.state);
            let want = match power {
                Power::Off => None,
                Power::Running => Some(SysState::Running),
                Power::Paused => Some(SysState::Paused),
                Power::Stopped => Some(SysState::Stopped),
            };
            assert_eq!(now, want, "{name} is {power:?} in the model");
        }
        let slots = fake::networks().into_iter().filter(|n| n.name.starts_with("GpuVM.slot")).count();
        assert!(slots <= model.peak_isolated, "{slots} isolated slots for at most {} isolated machines at once", model.peak_isolated);
        for id in &sut.deleted {
            assert!(fake::grants_of(id).is_empty(), "deleted system {id} keeps access to {:?}", fake::grants_of(id));
            assert!(fake::system(id).is_none_or(|s| s.ending), "deleted system {id} still exists");
        }
    }
}

prop_state_machine! {
    #![proptest_config(Config {
        cases: 96,
        // The same sequences at every run: a failure is a bug to fix, never a flake.
        rng_seed: RngSeed::Fixed(0x6770_7576_6d31),
        failure_persistence: None,
        max_shrink_iters: 4096,
        .. Config::default()
    })]
    #[test]
    fn machines_follow_the_model_through_random_sequences(sequential 1..40 => Sut);
}
