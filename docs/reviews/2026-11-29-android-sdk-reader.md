# Android build metadata reader

T1754. The AGP 8.2.0 build used sdklib 31.2.0 and failed the platform v4 schema check. The Gradle 9.4.1 / AGP 9.2.1 build reads both the platform v4 and system-image v5 schemas. CI runs the same check on the build classpath before assembling. Android compile and target SDK stay at 34. The runtime inventory was regenerated for Kotlin 2.2.10 and checked inside both unsigned release variants.

On the Linux build host, release and optimized assembly, lint, the Kotlin caller compile guard, and the separately generated synthetic camera benchmark APK passed. The complete hosted unit suite passed all 3,089 tests across 409 classes with fresh forks every 20 classes and produced the JaCoCo XML. Two earlier full-suite runs saw intermittent surface and inventory failures tracked by T1848/T1849. The merged tunnel benchmark compiled with its current Kotlin sources. No tablet app update was required.
