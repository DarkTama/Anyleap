# The shell user starts this class by name with app_process: R8 must neither remove nor rename it.
-keep class dev.anyleap.companion.shell.EndDnd {
    public static void main(java.lang.String[]);
}
# The helper (SPEC-45), started the same way, by the Companion itself.
-keep class dev.anyleap.companion.shell.Helper {
    public static void main(java.lang.String[]);
}

# JNA (the generated Rust bindings call the library through it). Its AAR ships no rules.
# - The native dispatch library looks up com/sun/jna/{Structure,Pointer,Callback,CallbackReference,
#   Native,...} and their fields (peer, memory, typeInfo, autoRead, autoWrite) by name. Without this
#   rule R8 renames Structure and Library (seen in mapping.txt) and loading the bindings fails.
-keep class com.sun.jna.** { *; }
# - A Library interface names the native symbols by its method names (uniffi_anyleap_proto_*).
-keep class * implements com.sun.jna.Library { *; }
# - Structure fields are read by name through @FieldOrder (RustBuffer, UniffiRustCallStatus, ...).
-keep class * extends com.sun.jna.Structure { *; }
# - Callbacks are invoked from native code through their single method.
-keep class * implements com.sun.jna.Callback { *; }
# - Keeping all of JNA keeps Native$AWT, which refers to java.awt: absent on Android, never called
#   (missing_rules.txt of the first keep-all build named exactly these four classes).
-dontwarn java.awt.Component
-dontwarn java.awt.GraphicsEnvironment
-dontwarn java.awt.HeadlessException
-dontwarn java.awt.Window

# The visible screen is saved with rememberSaveable as a Serializable enum, which writes the class
# name into the saved state. A later release must read the state an earlier one wrote (the system can
# restore it after an update), so the class name must not change between builds.
-keepnames class dev.anyleap.companion.ui.Screen
-keepclassmembers enum dev.anyleap.companion.ui.Screen { <fields>; }
