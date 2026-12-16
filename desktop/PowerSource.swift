import Foundation
import IOKit.ps

/// What powers the Mac during a long run. Analysis keeps the GPU busy for
/// hours: on battery it drains the Mac, and a weak charger makes a run slower
/// and warmer (charging and analysis share the same power budget).
struct PowerReading: Equatable {
    var onBattery: Bool
    var batteryPercent: Int?
    var adapterWatts: Int?

    /// Below this a charger cannot keep up with charging plus analysis.
    static let weakChargerWatts = 30
    /// On battery, a run stops cleanly at this charge so it can be resumed.
    static let pauseBatteryPercent = 15

    static func current() -> PowerReading? {
        guard let info = IOPSCopyPowerSourcesInfo()?.takeRetainedValue(),
            let sources = IOPSCopyPowerSourcesList(info)?.takeRetainedValue() as? [CFTypeRef]
        else { return nil }
        var reading = PowerReading(onBattery: false)
        var sawBattery = false
        for source in sources {
            guard
                let details = IOPSGetPowerSourceDescription(info, source)?
                    .takeUnretainedValue() as? [String: Any],
                details[kIOPSTypeKey] as? String == kIOPSInternalBatteryType
            else { continue }
            sawBattery = true
            reading.onBattery =
                details[kIOPSPowerSourceStateKey] as? String == kIOPSBatteryPowerValue
            if let current = details[kIOPSCurrentCapacityKey] as? Int,
                let maximum = details[kIOPSMaxCapacityKey] as? Int, maximum > 0
            {
                reading.batteryPercent = current * 100 / maximum
            }
        }
        // A desktop Mac has no battery and no adapter details worth reporting.
        guard sawBattery else { return nil }
        if !reading.onBattery,
            let adapter = IOPSCopyExternalPowerAdapterDetails()?.takeRetainedValue()
                as? [String: Any]
        {
            reading.adapterWatts = adapter[kIOPSPowerAdapterWattsKey] as? Int
        }
        return reading
    }

    /// Whether a running analysis should stop cleanly now.
    var shouldPause: Bool {
        onBattery && (batteryPercent ?? 100) <= Self.pauseBatteryPercent
    }

    /// A short notice for the run screen, or nil when power is fine.
    var notice: String? {
        if onBattery {
            return
                "Running on battery. Plug in a charger: analysis stops cleanly at \(Self.pauseBatteryPercent)% and can be resumed."
        }
        if let watts = adapterWatts, watts < Self.weakChargerWatts {
            return
                "This charger gives \(watts) W. Analysis runs slower and the Mac warms up; a \(Self.weakChargerWatts) W or stronger charger helps."
        }
        return nil
    }
}
