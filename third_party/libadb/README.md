# libadb-android (vendored)

Source: https://github.com/MuntashirAkon/libadb-android, tag `3.1.1`
(commit `c849886ebc6d48e7b46d967e78a6bb65c90c3b74`). Only the library module's
sources (`libadb/src/main`) are copied here, so the build does not need
JitPack.

Licence: GPL-3.0-or-later OR Apache-2.0 (see `COPYING` and `LICENSES/`).
Nestbox uses it under Apache-2.0.

Its dependencies are `androidx.annotation:annotation:1.9.1`,
`org.bouncycastle:bcprov-jdk15to18:1.81` (Maven Central) and
`com.github.MuntashirAkon.spake2-java:spake2-android:2.2.1`, which is the
vendored `third_party/spake2` module (LGPL-3.0).