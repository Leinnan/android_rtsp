# BoltFFI JNI lookups (verified against android/generated/kotlin/jni/jni_glue.c)
-keep class com.crayen.rtspcamera.bridge.Native { *; }
-keep class com.crayen.rtspcamera.bridge.BoltFfiErrorBufferException {
    public <init>(byte[]);
}
-keep class com.crayen.rtspcamera.bridge.CameraDelegateCallbacks {
    static ** free(long);
    static ** clone(long);
    static ** on_keyframe_needed(long);
    static ** on_snapshot_needed(long, long);
    static ** on_talkback_changed(long, boolean);
    static ** on_control(long, int);
    static ** on_viewers_changed(long, int);
}
