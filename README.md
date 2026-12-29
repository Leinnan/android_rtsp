<img src="assets/icon.png" width="72" height="72" alt="RTSP Camera icon" align="left" />

# RTSP Camera for Android

Turns an Android phone into an ordinary network camera. Anything that plays
RTSP can watch it: [wihaister](https://wihaister.com/), VLC, ffmpeg, network video recorders.

<br clear="left" />

- H.264 video, with AAC sound from the microphone
- Found by ONVIF apps ("Find cameras" in [wihaister](https://wihaister.com/))
- Snapshots
- Talkback: viewers can speak through the phone's loudspeaker
- Viewers can switch between the rear and front camera, and use the flash
- Always needs a login; a password is generated on first start
- Keeps running with the screen off

Needs Android 8 or newer.

## Use

1. Put the phone where it should look, on a charger, and press **Start camera**.
2. In [wihaister](https://wihaister.com/), use "Find cameras" and enter the username and password
   the app shows. In other programs, open the address from the app:

   ```
   ffplay -rtsp_transport tcp rtsp://admin:PASSWORD@PHONE:8554/live
   ```

The picture is turned to match how the phone is held when the camera starts.
If it was lying flat or is moved later, choose the orientation in the settings,
or stop and start the camera.

Settings also include **Power saving when idle** (pauses encoding while no
viewers are connected; on by default) and **Keep screen on** (off by default).

### Cameras and flash from a viewer

The app offers these as ONVIF presets: **Rear camera**, **Front camera**,
**Flash on** and **Flash off**. In [wihaister](https://wihaister.com/) they are in the camera
controls, under presets. Other ONVIF programs list them as PTZ presets. The
same buttons are in the app, and both stay in step.

- One camera streams at a time. Viewers stay connected while it changes.
- The flash belongs to the rear camera. "Flash on" is refused while the front
  camera is in use, and switching to the front camera turns the flash off.
- The presets are fixed: they cannot be renamed, added to or deleted.

| Port | Use |
|---|---|
| TCP 8554 | RTSP, can be changed in the settings |
| TCP 8080, else 8000 or 2020 | ONVIF, and `/snapshot.jpg` |
| UDP 3702 | ONVIF discovery |

## Limits

- **Local network only.** As with most RTSP cameras, the video is not
  encrypted. Don't forward these ports to the internet.
- RTP goes over the RTSP connection (TCP). Players that try UDP first are told
  to switch.
- One H.264 stream: no H.265, second stream, recording, or pan and tilt.
- Up to 8 viewers; one of them can talk at a time.
- The camera does not start by itself after a reboot. Android only lets an app
  start the camera while it is open.
- The camera runs even while nobody watches, so keep the phone on a charger.
- Some phones stop apps in the background. If the stream ends after a while,
  set the app's battery use to "Unrestricted" in the phone's settings.

## Build

Needs Rust with the Android targets, the Android SDK and NDK, `cargo-ndk`, and
the BoltFFI command line tool; `build-android.sh` says which version.

```
rustup target add aarch64-linux-android armv7-linux-androideabi x86_64-linux-android
just install          # build and install on the attached phone
just check            # tests, clippy and formatting
just fake-camera      # the same server on this computer, with a sample video
```

After a change to Kotlin only, `./gradlew :app:assembleDebug` in `android/` is
enough. After a change to Rust, run `build-android.sh` first, or `just apk`.

## How it is made

```
crates/rtsp_camera      the server: RTSP, RTP, ONVIF, login, talkback
crates/android_bridge   makes it callable from Kotlin
android                 the app: camera, encoders, screens
```

`rtsp_camera` knows nothing about Android and gets finished H.264 and AAC
frames. The app draws the camera's pictures upright with OpenGL before encoding
them, because H.264 over RTP has no way to say "this picture is sideways".

`CameraServer::serve_stream` serves RTSP over any byte stream, not only TCP
connections. A tunnel such as iroh can be added there.
