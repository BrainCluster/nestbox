#!/usr/bin/env python3
"""The phone's sensors run only while the guest uses them (Android 11 to 15).

The emulator's sensors HAL turns all its sensors on at its start and never off,
only ignoring what nobody asked for. In Nestbox those are the phone's: its
gyroscope and compass ran for as long as the guest was on the screen. Now each
is turned on and off with the guest's.

From Android 13 the HAL also tells the host how often to read them, but before
it counts the sensor that is being turned on: a gyroscope alone kept the
rate of the screen's rotation. It counts that one now.

Usage: sensoroff.py <device/generic/goldfish/sensors/multihal_sensors.cpp>
"""
import sys
from pathlib import Path

path = Path(sys.argv[1])
with open(path, encoding="utf-8", newline="") as f:
    s = f.read()


def change(old, new):
    global s
    if s.count(old) != 1:
        sys.exit(f"sensoroff.py: expected one place in {path}, found {s.count(old)}: {old.strip()[:60]}")
    s = s.replace(old, new)


OFF = """        m_activeSensorsMask = m_activeSensorsMask & ~(1u << sensorHandle);
    }
"""
if "setAllSensorsReporting(" in s:  # Android 15
    change(OFF, OFF + """    // Nestbox: the host's sensor too. Without a connection the listener
    // thread does it, when it has one.
    setSensorsReportingImpl(*m_sensorsTransport, sensorHandle, enabled);
""")
    change("""        LOG_ALWAYS_FATAL_IF(!setAllSensorsReporting(
            *st, m_availableSensorsMask, true));

        {
            std::unique_lock<std::mutex> lock(m_mtx);
""", """
        {
            std::unique_lock<std::mutex> lock(m_mtx);
            // Nestbox: only the sensors in use.
            LOG_ALWAYS_FATAL_IF(!setAllSensorsReporting(
                *st, m_activeSensorsMask, true));
""")
else:
    change(OFF, OFF + """    // Nestbox: the host's sensor too.
    activateQemuSensorImpl(m_qemuSensorsFd.get(), sensorHandle, enabled);
""")
    change("""    setAllQemuSensors(true);   // we need to start sampling sensors for batching
""", "")
if "set-delay" in s or "setSensorsUpdateIntervalMs(" in s:
    change("""        auto activeSensorsMask = m_activeSensorsMask;
""", """        // Nestbox: with this one, which activate() turns on next.
        auto activeSensorsMask = m_activeSensorsMask | (1u << sensorHandle);
""")
with open(path, "w", encoding="utf-8", newline="") as f:
    f.write(s)
print("sensoroff.py: patched", path)
