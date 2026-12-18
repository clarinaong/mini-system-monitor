use super::BatteryMetrics;
use core_foundation::{
    array::{CFArray, CFArrayRef},
    base::{CFType, CFTypeRef, TCFType},
    boolean::CFBoolean,
    dictionary::{CFDictionary, CFDictionaryRef},
    number::CFNumber,
    string::CFString,
};

type Description = CFDictionary<CFString, CFType>;

#[link(name = "IOKit", kind = "framework")]
unsafe extern "C" {
    fn IOPSCopyPowerSourcesInfo() -> CFTypeRef;
    fn IOPSCopyPowerSourcesList(info: CFTypeRef) -> CFArrayRef;
    fn IOPSGetPowerSourceDescription(info: CFTypeRef, source: CFTypeRef) -> CFDictionaryRef;
}

fn value<T: core_foundation::ConcreteCFType>(description: &Description, key: &str) -> Option<T> {
    description
        .find(CFString::new(key))
        .and_then(|v| v.downcast())
}

fn parse(description: &Description) -> Result<Option<BatteryMetrics>, String> {
    if value::<CFString>(description, "Type")
        .map(|s| s.to_string())
        .as_deref()
        != Some("InternalBattery")
    {
        return Ok(None);
    }
    if value::<CFBoolean>(description, "Is Present").is_some_and(|b| !bool::from(b)) {
        return Ok(None);
    }
    let current = value::<CFNumber>(description, "Current Capacity")
        .and_then(|n| n.to_i64())
        .ok_or("Battery current capacity is unavailable")?;
    let maximum = value::<CFNumber>(description, "Max Capacity")
        .and_then(|n| n.to_i64())
        .ok_or("Battery maximum capacity is unavailable")?;
    if maximum <= 0 || current < 0 || current > maximum {
        return Err("Battery capacity is invalid".into());
    }
    let charging = value::<CFBoolean>(description, "Is Charging").map(bool::from);
    let charged = value::<CFBoolean>(description, "Is Charged").map(bool::from);
    let source = value::<CFString>(description, "Power Source State").map(|s| s.to_string());
    let status = if charging == Some(true) {
        "Charging"
    } else if source.as_deref() == Some("Battery Power") {
        "Discharging"
    } else if source.as_deref() == Some("AC Power") {
        if charged == Some(true) || current == maximum {
            "Full"
        } else {
            "Unknown"
        }
    } else {
        "Unknown"
    };
    Ok(Some(BatteryMetrics {
        percentage: (current as f64 / maximum as f64 * 100.0) as f32,
        status: status.into(),
    }))
}

pub(super) fn read_battery() -> Result<Option<BatteryMetrics>, String> {
    unsafe {
        let info = IOPSCopyPowerSourcesInfo();
        if info.is_null() {
            return Err("macOS power source information is unavailable".into());
        }
        let info = CFType::wrap_under_create_rule(info);
        let sources = IOPSCopyPowerSourcesList(info.as_CFTypeRef());
        if sources.is_null() {
            return Err("macOS power source list is unavailable".into());
        }
        let sources = CFArray::<CFType>::wrap_under_create_rule(sources);
        for source in sources.iter() {
            let description =
                IOPSGetPowerSourceDescription(info.as_CFTypeRef(), source.as_CFTypeRef());
            if description.is_null() {
                return Err("macOS power source description is unavailable".into());
            }
            let description = Description::wrap_under_get_rule(description);
            if let Some(battery) = parse(&description)? {
                return Ok(Some(battery));
            }
        }
        Ok(None)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn description(current: i64, maximum: i64, source: &str, charging: bool) -> Description {
        Description::from_CFType_pairs(&[
            (
                CFString::new("Type"),
                CFString::new("InternalBattery").as_CFType(),
            ),
            (
                CFString::new("Current Capacity"),
                CFNumber::from(current).as_CFType(),
            ),
            (
                CFString::new("Max Capacity"),
                CFNumber::from(maximum).as_CFType(),
            ),
            (
                CFString::new("Power Source State"),
                CFString::new(source).as_CFType(),
            ),
            (
                CFString::new("Is Charging"),
                CFBoolean::from(charging).as_CFType(),
            ),
        ])
    }

    #[test]
    fn reads_charge_without_design_capacity() {
        let battery = parse(&description(75, 100, "Battery Power", false))
            .unwrap()
            .unwrap();
        assert_eq!(battery.percentage, 75.0);
        assert_eq!(battery.status, "Discharging");
    }

    #[test]
    fn distinguishes_charging_full_and_paused_charging() {
        for (current, charging, expected) in [
            (75, true, "Charging"),
            (100, false, "Full"),
            (75, false, "Unknown"),
        ] {
            let battery = parse(&description(current, 100, "AC Power", charging))
                .unwrap()
                .unwrap();
            assert_eq!(battery.status, expected);
        }
    }

    #[test]
    fn rejects_invalid_capacity_and_ignores_other_sources() {
        for (current, maximum) in [(-1, 100), (1, 0), (101, 100)] {
            assert!(parse(&description(current, maximum, "Battery Power", false)).is_err());
        }
        assert!(
            parse(&Description::from_CFType_pairs(&[(
                CFString::new("Type"),
                CFString::new("UPS").as_CFType()
            )]))
            .unwrap()
            .is_none()
        );
    }

    #[test]
    fn handles_absent_battery_and_missing_or_wrong_capacity_types() {
        let absent = Description::from_CFType_pairs(&[
            (
                CFString::new("Type"),
                CFString::new("InternalBattery").as_CFType(),
            ),
            (
                CFString::new("Is Present"),
                CFBoolean::from(false).as_CFType(),
            ),
        ]);
        assert!(parse(&absent).unwrap().is_none());
        for capacity in [None, Some(CFString::new("75").as_CFType())] {
            let mut pairs = vec![(
                CFString::new("Type"),
                CFString::new("InternalBattery").as_CFType(),
            )];
            if let Some(capacity) = capacity {
                pairs.push((CFString::new("Current Capacity"), capacity));
            }
            assert!(parse(&Description::from_CFType_pairs(&pairs)).is_err());
        }
    }

    #[test]
    fn native_power_source_read_succeeds() {
        let result = read_battery().expect("macOS power source read failed");
        if let Some(battery) = result {
            assert!((0.0..=100.0).contains(&battery.percentage));
            println!(
                "Native battery: {}%, {}",
                battery.percentage, battery.status
            );
        }
    }
}
