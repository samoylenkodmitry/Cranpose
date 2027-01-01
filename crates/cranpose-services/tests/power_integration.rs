use std::{
    cell::RefCell,
    rc::Rc,
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
    time::{Duration, Instant},
};

use cranpose_core::{Composition, MemoryApplier, location_key};
use cranpose_macros::composable;
use cranpose_services::{
    BatteryStatus, PowerCapabilities, PowerMonitor, PowerReading, PowerState, ThermalState,
    clear_platform_power_monitor, publish_power_state, rememberPowerState,
    set_platform_power_monitor,
};

use crate::composition_support::serial;

struct CountingPowerMonitor {
    reads: Arc<AtomicUsize>,
    thermal: ThermalState,
    percent: u8,
}

impl CountingPowerMonitor {
    fn new(reads: Arc<AtomicUsize>, thermal: ThermalState, percent: u8) -> Self {
        Self {
            reads,
            thermal,
            percent,
        }
    }
}

impl PowerMonitor for CountingPowerMonitor {
    fn capabilities(&self) -> PowerCapabilities {
        PowerCapabilities {
            thermal: true,
            battery: true,
            background_restriction: true,
        }
    }

    fn thermal_state(&self) -> PowerReading<ThermalState> {
        self.reads.fetch_add(1, Ordering::SeqCst);
        PowerReading::Known(self.thermal)
    }

    fn battery_status(&self) -> PowerReading<BatteryStatus> {
        self.reads.fetch_add(1, Ordering::SeqCst);
        PowerReading::Known(BatteryStatus {
            percent: self.percent,
            charging: true,
        })
    }

    fn unrestricted_background_work(&self) -> PowerReading<bool> {
        self.reads.fetch_add(1, Ordering::SeqCst);
        PowerReading::Known(true)
    }
}

#[composable]
fn ObservePower(observed: Rc<RefCell<Option<PowerState>>>) {
    let state = rememberPowerState();
    *observed.borrow_mut() = Some(state.value());
}

fn pump_power_composition(
    composition: &mut Composition<MemoryApplier>,
    done: impl Fn() -> bool,
) -> bool {
    let runtime = composition.runtime_handle();
    let deadline = Instant::now() + Duration::from_secs(5);
    while Instant::now() < deadline {
        runtime.drain_ui();
        composition
            .process_invalid_scopes()
            .expect("invalid power scope recomposition succeeds");
        if done() {
            return true;
        }
        std::thread::yield_now();
    }
    done()
}

#[test]
fn power_monitor_reads_nothing_until_an_observer_arrives_and_receives_updates() {
    let _guard = serial();
    clear_platform_power_monitor();

    let initial_reads = Arc::new(AtomicUsize::new(0));
    set_platform_power_monitor(Arc::new(CountingPowerMonitor::new(
        Arc::clone(&initial_reads),
        ThermalState::Light,
        82,
    )));
    assert_eq!(
        initial_reads.load(Ordering::SeqCst),
        0,
        "registering a power monitor with no observers must not read power_state()"
    );

    let observed: Rc<RefCell<Option<PowerState>>> = Rc::new(RefCell::new(None));
    let mut composition = Composition::new(MemoryApplier::new());
    {
        let observed = Rc::clone(&observed);
        composition
            .render(location_key(file!(), line!(), column!()), move || {
                ObservePower(Rc::clone(&observed));
            })
            .expect("composition renders rememberPowerState");
    }
    // Start `CollectEvents` before publishing updates, matching live frames.
    assert!(pump_power_composition(&mut composition, || true));

    assert!(
        initial_reads.load(Ordering::SeqCst) >= 3,
        "late rememberPowerState() must read live state from the installed monitor"
    );
    assert_eq!(
        *observed.borrow(),
        Some(PowerState {
            thermal: PowerReading::Known(ThermalState::Light),
            battery: PowerReading::Known(BatteryStatus {
                percent: 82,
                charging: true,
            }),
            unrestricted_background_work: PowerReading::Known(true),
        })
    );

    let published = PowerState {
        thermal: PowerReading::Known(ThermalState::Severe),
        battery: PowerReading::Known(BatteryStatus {
            percent: 15,
            charging: false,
        }),
        unrestricted_background_work: PowerReading::Known(false),
    };
    publish_power_state(published);
    assert!(
        pump_power_composition(&mut composition, || *observed.borrow() == Some(published)),
        "late rememberPowerState() must receive subsequent publish_power_state updates"
    );

    let replacement_reads = Arc::new(AtomicUsize::new(0));
    set_platform_power_monitor(Arc::new(CountingPowerMonitor::new(
        Arc::clone(&replacement_reads),
        ThermalState::Moderate,
        64,
    )));
    let expected_replacement = PowerState {
        thermal: PowerReading::Known(ThermalState::Moderate),
        battery: PowerReading::Known(BatteryStatus {
            percent: 64,
            charging: true,
        }),
        unrestricted_background_work: PowerReading::Known(true),
    };
    assert!(
        replacement_reads.load(Ordering::SeqCst) >= 3,
        "replacing a monitor while observers exist must read and publish the new state"
    );
    assert!(
        pump_power_composition(&mut composition, || {
            *observed.borrow() == Some(expected_replacement)
        }),
        "active rememberPowerState() must observe a replacement monitor's state"
    );

    drop(composition);
    clear_platform_power_monitor();
}
