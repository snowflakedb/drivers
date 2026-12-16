package coreabi

// The constant below locks the driver and the core modules to one version.
// Outside a release it is DriverDevel. A release renames it after the driver
// version (for example DriverV0_1_0), and every core module of that release
// references the renamed constant, so a core paired with a driver of another
// version fails to compile.
const DriverDevel = true
