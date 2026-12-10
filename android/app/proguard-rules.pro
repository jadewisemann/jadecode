# 지금은 축소(minify)를 켜지 않는다. 켜게 되면 Rust가 JNI로 이름으로 찾는 클래스를 남긴다.
-keep class com.longbridge.nsh.** { *; }
-keep class dev.jadewisemann.jadecode.Vault { *; }
