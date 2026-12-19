set_project("iris_android")
set_xmakever("3.1.1")
set_languages("c++17")
set_policy("package.precompiled", false)
add_rules("mode.release", "mode.debug")
add_cxflags("-fPIC")

local root = "../../.."
local rtc = root .. "/.native/android/minirtc"
-- Build tools use host Python. Do not cross-compile an unrelated interpreter.
add_requireconfs("**.python", {system = true})
add_requireconfs("**.ca-certificates", {system = false})
includes(rtc)
add_requires("openssl3 3.3.2", {system = false, configs = {shared = false}})

target("iris_android")
    set_kind("shared")
    add_deps("minirtc")
    add_packages("libyuv", "openssl3")
    add_files("jni.cpp", root .. "/native/rtc.cpp")
    add_includedirs(rtc .. "/src/api", "../../core/include")
    add_linkdirs(root .. "/target/aarch64-linux-android/release")
    add_links("iris_mobile")
    add_syslinks("android", "mediandk", "aaudio", "log", "dl", "m", "z")
    add_shflags("-Wl,-soname,libiris_android.so",
                "-Wl,-z,max-page-size=16384", "-Wl,-z,common-page-size=16384",
                "-Wl,-z,defs", "-Wl,--exclude-libs,ALL", {force = true})
    set_targetdir("../app/build/native/arm64-v8a")
target_end()
