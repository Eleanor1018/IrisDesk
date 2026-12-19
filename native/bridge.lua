
target_end()
if is_plat("macosx") then
    add_requireconfs("**.python", {system = true})
end
add_requires("libsdl3 3.4.20", {system = false, configs = {shared = false}})
target("iris_native")
    set_kind("shared")
    set_targetdir("../../native/out")
    add_deps("minirtc")
    add_packages("libsdl3")
    add_includedirs("src/api")
    add_files("../../native/*.cpp")
    if is_plat("macosx") then
        add_files("../../native/*.mm", {mxxflags = "-fobjc-arc"})
        add_frameworks("ScreenCaptureKit", "CoreGraphics", "Cocoa", "CoreFoundation")
    elseif is_plat("windows") then
        add_defines("IRIS_VIEWER_EXPORTS")
        add_files("../../native/iris_native.def")
        add_syslinks("Wtsapi32", "d3d11", "dxgi", "Shell32", "Advapi32", "Dnsapi", "Shlwapi",
            "Crypt32", "ws2_32", "User32", "Strmiids", "Mfuuid", "Mfplat", "Mf", "Secur32", "Bcrypt")
    else
        add_sysincludedirs("/usr/include/pipewire-0.3", "/usr/include/spa-0.2")
        add_syslinks("xcb", "systemd", "pipewire-0.3", "dl")
    end
target_end()
