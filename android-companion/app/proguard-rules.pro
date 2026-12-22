# The shell user starts this class by name with app_process: R8 must neither remove nor rename it.
-keep class dev.anyleap.companion.shell.EndDnd {
    public static void main(java.lang.String[]);
}
