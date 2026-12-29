set positional-arguments

# List the recipes
default:
    @just --list

# Run the tests and checks that need no phone
check:
    cargo fmt --all --check
    cargo clippy --workspace --all-targets -- -D warnings
    cargo test --workspace

# Check Rust dependencies for known security advisories
audit:
    cargo audit

# Run Android JVM unit tests and lint
android-check:
    cd android && ./gradlew :app:testDebugUnitTest :app:lintDebug

# Build a release APK with R8 shrinking across all supported ABIs
release:
    ./build-android.sh all release
    cd android && ./gradlew :app:assembleRelease

# Serve a sample video as if from a phone (login admin / test-camera)
fake-camera port="8554":
    cargo run -p rtsp_camera --example fake_camera -- {{ port }}

# Build the app; target is device, emulator or all
apk target="device":
    ./build-android.sh {{ target }} debug
    cd android && ./gradlew :app:assembleDebug

# Build the app and install it; arguments go to adb, such as -s SERIAL
install *adb_args: apk
    adb "$@" install -r android/app/build/outputs/apk/debug/app-debug.apk
