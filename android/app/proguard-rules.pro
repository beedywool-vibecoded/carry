# Carry's release build (R8). Capacitor keeps its plugins through its own consumer rules; the
# services, receivers and the worker are kept because the manifest (or WorkManager by name) needs them.
-keep class casa.mignon.carry.sync.SyncWorker { <init>(...); }
# OkHttp's optional TLS providers are not shipped
-dontwarn okhttp3.internal.platform.**
-dontwarn org.conscrypt.**
-dontwarn org.bouncycastle.**
-dontwarn org.openjsse.**
