//! macOS arm64：编译并静态链接 Apple 原生 ASR/VAD 模块（speech-swift）。
//! 其他平台或设置 COURSE2MD_NO_APPLE=1 时跳过（course2md 回落 llama.cpp 路径）。

use std::path::{Path, PathBuf};
use std::process::Command;

fn main() {
    let target_os = std::env::var("CARGO_CFG_TARGET_OS").unwrap_or_default();
    let target_arch = std::env::var("CARGO_CFG_TARGET_ARCH").unwrap_or_default();
    let skip = std::env::var_os("COURSE2MD_NO_APPLE").is_some();
    println!("cargo:rerun-if-env-changed=COURSE2MD_NO_APPLE");
    println!("cargo:rerun-if-changed=../../native/apple-asr/Package.swift");
    // swift package update 只改 resolved 文件；漏掉它会让本地构建静默链接旧静态库
    println!("cargo:rerun-if-changed=../../native/apple-asr/Package.resolved");
    println!("cargo:rerun-if-changed=../../native/apple-asr/Sources");

    if target_os != "macos" || target_arch != "aarch64" || skip {
        return;
    }
    if !swiftc_available() {
        without_apple_module(
            "未找到 swiftc（需要 Xcode Command Line Tools），跳过 Apple 原生模块；coreml 后端不可用",
            &[],
        );
        return;
    }

    let pkg = workspace_root().join("native/apple-asr");
    let build_dir = pkg.join(".build/release");
    let has_metal = xcrun_metal_available();

    // 无条件跑 swift build：SPM 自己做增量（无变动时秒级返回）。
    // 曾经的「libCAppleASR.a 存在即跳过」stamp 判断是真 bug：
    // 只改 Swift 源码（不碰 Package.swift）时会链上旧的静态库。
    //
    // 当系统 xcrun metal 可用时优先 swiftbuild（Swift 6.2+），直接产出 default.metallib；
    // 若 Xcode 升级后 MetalToolchain 版本脱节导致 xcrun metal 失败，则回退 native 构建
    // 编译 libCAppleASR.a，并挂载本机 AssetsV2 缓存的 Metal.xctoolchain 编译 metallib。
    if let Err(reports) = build_swift_package(&pkg, has_metal) {
        without_apple_module(
            "swift build 失败（见上方输出），跳过 Apple 原生模块；coreml 后端不可用",
            &reports,
        );
        return;
    }

    let out_dir = PathBuf::from(std::env::var_os("OUT_DIR").expect("OUT_DIR"));
    let Some(bundle) = resolve_metallib(&pkg, &build_dir, &out_dir, has_metal) else {
        without_metallib(&format!(
            "未找到或无法编译 mlx.metallib（{}），跳过 Apple 原生模块；coreml 后端不可用",
            pkg.join(".build").display()
        ));
        return;
    };
    // OUT_DIR = <target>/[<triple>/]<profile>/build/<pkg>-<hash>/out (Cargo
    // before 1.100) or <target>/[<triple>/]<profile>/build/<pkg>/<hash>/out
    // (its build-dir layout since), so the parent of the `build` directory is
    // the executable's directory. Cargo has no stable way to name it; the
    // layout is also hard-coded by the consumers of this copy: release.yml
    // ("Collect mlx.metallib"), desktop/scripts/package.py and
    // desktop/scripts/ux_fixture.py.
    let Some(exe_dir) = out_dir
        .ancestors()
        .find(|dir| dir.file_name().is_some_and(|name| name == "build"))
        .and_then(Path::parent)
    else {
        without_metallib(&format!(
            "无法从 OUT_DIR（{}）推出可执行文件目录",
            out_dir.display()
        ));
        return;
    };
    let dest = exe_dir.join("mlx.metallib");
    if let Err(error) = std::fs::copy(&bundle, &dest) {
        without_metallib(&format!(
            "无法复制 mlx.metallib 到 {}：{error}",
            exe_dir.display()
        ));
        return;
    }

    println!("cargo:rustc-cfg=apple_native");
    // Crates using this one read it as DEP_C2M_APPLE_ASR_APPLE_NATIVE: a cfg stops at its crate.
    println!("cargo:apple_native=1");
    println!("cargo:rustc-link-search=native={}", build_dir.display());
    // libCAppleASR.a 已包含 speech-swift 及其依赖（MLX 等）的全部对象
    println!("cargo:rustc-link-lib=static=CAppleASR");
    // 框架（对象内嵌 autolink 提示，这里显式列出关键项以保证链接顺序）
    for fw in [
        "Foundation",
        "CoreML",
        "Metal",
        "Accelerate",
        "CoreFoundation",
        "AVFoundation",
        "AVFAudio",
        "AppKit",
        "CoreAudio",
        "CryptoKit",
        "NaturalLanguage",
        "Network",
        "Security",
        "CoreGraphics",
    ] {
        println!("cargo:rustc-link-lib=framework={fw}");
    }
    // Swift 运行时 overlay（/usr/lib/swift，macOS 15+ 系统自带）。
    // 下面这份手写 dylib 列表来源：`swift build -v` 的实际链接行；
    // Xcode 升级后若出现链接错误（缺 Swift 符号），需先核对本列表是否有增删。
    println!("cargo:rustc-link-search=native=/usr/lib/swift");
    for dylib in [
        "swiftCore",
        "swift_Concurrency",
        "swift_Builtin_float",
        "swift_errno",
        "swiftAccelerate",
        "swiftAVFoundation",
        "swiftCoreAudio",
        "swiftCoreFoundation",
        "swiftCoreImage",
        "swiftCoreMIDI",
        "swiftDarwin",
        "swiftDispatch",
        "swiftIOKit",
        "swiftMetal",
        "swiftNaturalLanguage",
        "swiftObjectiveC",
        "swiftObservation",
        "swiftos",
        "swiftOSLog",
        "swiftQuartzCore",
        "swiftRegexBuilder",
        "swiftsimd",
        "swiftSpatial",
        "swift_StringProcessing",
        "swiftUniformTypeIdentifiers",
        "swiftXPC",
    ] {
        println!("cargo:rustc-link-lib=dylib={dylib}");
    }
    println!("cargo:rustc-link-lib=dylib=c++");
    println!("cargo:rustc-link-lib=dylib=objc");
    // A link argument stops at this package too; each executable above sets its own.
    println!("cargo:rustc-link-arg=-Wl,-rpath,/usr/lib/swift");

    // Swift 5 语言模式包的兼容钩子 + clang 运行时（___isPlatformVersionAtLeast 等）
    let devdir = xcode_devdir();
    if let Some(swift_lib) = devdir.as_deref().and_then(toolchain_swift_lib_dir) {
        println!("cargo:rustc-link-search=native={}", swift_lib.display());
        println!("cargo:rustc-link-lib=static=swiftCompatibility56");
    }
    if let Some(rt) = devdir.as_deref().and_then(find_clang_rt_osx_dir) {
        println!("cargo:rustc-link-search=native={}", rt.display());
        println!("cargo:rustc-link-lib=static=clang_rt.osx");
    }
}

/// The Apple module cannot be built. A development build carries on without it, so
/// a machine lacking Xcode can still work on everything else; a release build stops,
/// because it would otherwise ship without local speech recognition and say nothing.
/// `COURSE2MD_NO_APPLE=1` is how a release leaves the module out on purpose.
fn without_apple_module(reason: &str, reports: &[String]) {
    if std::env::var("PROFILE").as_deref() == Ok("release") {
        for report in reports {
            eprintln!("{report}");
        }
        eprintln!("{reason}");
        eprintln!(
            "release builds must include the Apple module; set COURSE2MD_NO_APPLE=1 to build without it"
        );
        std::process::exit(1);
    }
    for report in reports {
        println!("cargo:warning={report}");
    }
    println!("cargo:warning={reason}");
}

/// The Swift build succeeded but left no Metal library, as the native build system
/// does, for one. Apple recognition would fail at run time, so a release stops here
/// as it does for a failed build; a development build only warns.
fn without_metallib(reason: &str) {
    if std::env::var("PROFILE").as_deref() == Ok("release") {
        eprintln!("{reason}");
        eprintln!(
            "release builds must include mlx.metallib; set COURSE2MD_NO_APPLE=1 to build without the Apple module"
        );
        std::process::exit(1);
    }
    println!("cargo:warning={reason}");
}

/// Builds the Swift package with the newest option set the toolchain accepts:
/// the Swift Build engine (which compiles MLX's Metal shaders into
/// default.metallib) when `xcrun metal` runs, or `--build-system native` when
/// Xcode's MetalToolchain is version-skewed.
fn build_swift_package(pkg: &Path, has_metal: bool) -> Result<(), Vec<String>> {
    const SWIFTBUILD_ATTEMPTS: [&[&str]; 4] = [
        &[
            "--build-system",
            "swiftbuild",
            "--disable-experimental-prebuilts",
        ],
        &["--build-system", "swiftbuild"],
        &["--disable-experimental-prebuilts"],
        &[],
    ];
    const NATIVE_ATTEMPTS: [&[&str]; 2] = [
        &[
            "--build-system",
            "native",
            "--disable-experimental-prebuilts",
        ],
        &["--build-system", "native"],
    ];
    let attempts: &[&[&str]] = if has_metal {
        &SWIFTBUILD_ATTEMPTS
    } else {
        &NATIVE_ATTEMPTS
    };
    let version = Command::new("swift")
        .arg("--version")
        .output()
        .map(|out| {
            let text = String::from_utf8_lossy(&out.stdout);
            format!(
                "{}|metal={has_metal}",
                text.lines().next().unwrap_or_default().trim()
            )
        })
        .unwrap_or_default();
    let cache = PathBuf::from(std::env::var_os("OUT_DIR").unwrap()).join("swift-build-args");
    let cached: Option<Vec<String>> = std::fs::read_to_string(&cache).ok().and_then(|text| {
        let mut lines = text.lines();
        (lines.next() == Some(version.as_str())).then(|| lines.map(str::to_owned).collect())
    });
    let build = |extra: &[String]| {
        run(Command::new("swift")
            // Only what Package.resolved records: a build never moves a dependency.
            .args(["build", "-c", "release", "--force-resolved-versions"])
            .args(extra)
            .current_dir(pkg))
    };
    if let Some(extra) = &cached
        && build(extra).is_ok()
    {
        return Ok(());
    }
    let mut reports = Vec::new();
    for attempt in attempts {
        let extra: Vec<String> = attempt.iter().map(|arg| (*arg).to_owned()).collect();
        if cached.as_ref() == Some(&extra) {
            continue;
        }
        match build(&extra) {
            Ok(()) => {
                let _ = std::fs::write(&cache, [version, extra.join("\n")].join("\n"));
                return Ok(());
            }
            Err(report) => reports.push(report),
        }
    }
    Err(reports)
}

fn resolve_metallib(
    pkg: &Path,
    build_dir: &Path,
    out_dir: &Path,
    has_metal: bool,
) -> Option<PathBuf> {
    let vendored = pkg.join("mlx.metallib");
    if vendored.is_file() {
        return Some(vendored);
    }
    if has_metal {
        let products = build_dir
            .canonicalize()
            .unwrap_or_else(|_| build_dir.to_path_buf());
        let expect = products.join("mlx-swift_Cmlx.bundle/Contents/Resources/default.metallib");
        if expect.is_file() {
            return Some(expect);
        }
        if let Some(found) = find_file_recursive(&pkg.join(".build"), "default.metallib", 8) {
            return Some(found);
        }
    }
    compile_metallib_from_cached_asset(pkg, out_dir)
        .or_else(|| find_file_recursive(&pkg.join(".build"), "default.metallib", 8))
}

struct MountedImage(PathBuf);

impl Drop for MountedImage {
    fn drop(&mut self) {
        let _ = Command::new("hdiutil")
            .args(["detach", "-quiet"])
            .arg(&self.0)
            .status();
        let _ = std::fs::remove_dir(&self.0);
    }
}

/// Compiles MLX's `.metal` kernels using a downloaded macOS `MetalToolchain` asset
/// image when Xcode upgraded ahead of its active toolchain registration.
fn compile_metallib_from_cached_asset(pkg: &Path, out_dir: &Path) -> Option<PathBuf> {
    let resolved = std::fs::read_to_string(pkg.join("Package.resolved")).ok()?;
    let cached_lib = out_dir.join("cached-mlx.metallib");
    let cached_stamp = out_dir.join("cached-mlx.resolved");
    if cached_lib.is_file()
        && std::fs::read_to_string(&cached_stamp).ok().as_deref() == Some(resolved.as_str())
    {
        return Some(cached_lib);
    }
    let metal_root = pkg.join(".build/checkouts/mlx-swift/Source/Cmlx/mlx-generated/metal");
    if !metal_root.is_dir() {
        return None;
    }
    let dmg = find_cached_metal_dmg()?;
    let sdk_out = Command::new("xcrun")
        .arg("--show-sdk-path")
        .output()
        .ok()
        .filter(|o| o.status.success())?;
    let sdk = String::from_utf8_lossy(&sdk_out.stdout).trim().to_owned();

    let mount_dir = out_dir.join(format!("metal-mnt-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&mount_dir);
    std::fs::create_dir_all(&mount_dir).ok()?;
    let attached = Command::new("diskutil")
        .args([
            "image",
            "attach",
            "--readOnly",
            "--mountOptions",
            "nobrowse",
            "--mountPoint",
        ])
        .arg(&mount_dir)
        .arg(&dmg)
        .output()
        .map(|o| o.status.success())
        .unwrap_or(false);
    if !attached {
        let _ = std::fs::remove_dir(&mount_dir);
        return None;
    }
    let _mount_guard = MountedImage(mount_dir.clone());
    let metal_bin = mount_dir.join("Metal.xctoolchain/usr/bin/metal");
    let metallib_bin = mount_dir.join("Metal.xctoolchain/usr/bin/metallib");
    if !metal_bin.is_file() || !metallib_bin.is_file() {
        return None;
    }

    let air_dir = out_dir.join("metal-air");
    let _ = std::fs::remove_dir_all(&air_dir);
    std::fs::create_dir_all(&air_dir).ok()?;
    let mut sources = Vec::new();
    collect_ext_files(&metal_root, "metal", &mut sources);
    sources.sort();
    if sources.is_empty() {
        return None;
    }
    let mlx_inc = pkg.join(".build/checkouts/mlx-swift/Source/Cmlx/mlx");
    let mut airs = Vec::with_capacity(sources.len());
    for (idx, src) in sources.iter().enumerate() {
        let air = air_dir.join(format!("{idx}.air"));
        let ok = Command::new(&metal_bin)
            .args([
                "-c",
                "-target",
                "air64-apple-macos14.0",
                "-isysroot",
                &sdk,
                "-fmetal-math-mode=fast",
                "-fmetal-math-fp32-functions=fast",
            ])
            .arg(format!("-I{}", metal_root.display()))
            .arg(format!("-I{}", mlx_inc.display()))
            .arg(src)
            .arg("-o")
            .arg(&air)
            .output()
            .map(|o| o.status.success())
            .unwrap_or(false);
        if !ok {
            return None;
        }
        airs.push(air);
    }
    let linked = Command::new(&metallib_bin)
        .args(&airs)
        .arg("-o")
        .arg(&cached_lib)
        .output()
        .map(|o| o.status.success())
        .unwrap_or(false);
    let _ = std::fs::remove_dir_all(&air_dir);
    if linked && cached_lib.is_file() {
        let _ = std::fs::write(&cached_stamp, resolved);
        Some(cached_lib)
    } else {
        None
    }
}

fn find_cached_metal_dmg() -> Option<PathBuf> {
    let assets = Path::new("/System/Library/AssetsV2/com_apple_MobileAsset_MetalToolchain");
    let mut dmgs = Vec::new();
    for entry in std::fs::read_dir(assets).ok()?.flatten() {
        let restore = entry.path().join("AssetData/Restore");
        if let Ok(files) = std::fs::read_dir(restore) {
            for file in files.flatten() {
                let p = file.path();
                if p.extension().and_then(|s| s.to_str()) == Some("dmg") && p.is_file() {
                    dmgs.push(p);
                }
            }
        }
    }
    dmgs.sort();
    dmgs.pop()
}

fn collect_ext_files(dir: &Path, ext: &str, out: &mut Vec<PathBuf>) {
    if let Ok(rd) = std::fs::read_dir(dir) {
        for e in rd.flatten() {
            let p = e.path();
            if p.is_dir() {
                collect_ext_files(&p, ext, out);
            } else if p.extension().and_then(|s| s.to_str()) == Some(ext) {
                out.push(p);
            }
        }
    }
}

fn xcrun_metal_available() -> bool {
    Command::new("xcrun")
        .args(["metal", "-v"])
        .output()
        .map(|o| o.status.success())
        .unwrap_or(false)
}

fn xcode_devdir() -> Option<PathBuf> {
    let out = Command::new("xcode-select").arg("-p").output().ok()?;
    out.status
        .success()
        .then(|| PathBuf::from(String::from_utf8_lossy(&out.stdout).trim()))
}

/// toolchain 的 usr/lib/swift/macosx 目录。
fn toolchain_swift_lib_dir(devdir: &Path) -> Option<PathBuf> {
    if let Ok(rd) = std::fs::read_dir(devdir.join("Toolchains")) {
        for e in rd.flatten() {
            let d = e.path().join("usr/lib/swift/macosx");
            if d.join("libswiftCompatibility56.a").is_file() {
                return Some(d);
            }
        }
    }
    None
}

/// 定位 toolchain 内的 libclang_rt.osx.a，返回其所在目录。
fn find_clang_rt_osx_dir(devdir: &Path) -> Option<PathBuf> {
    let mut candidates = vec![];
    // clang 运行时位于 Toolchains/<TC>/usr/lib/clang/...（也兼容旧布局 usr/lib/clang）
    if let Ok(rd) = std::fs::read_dir(devdir.join("Toolchains")) {
        for e in rd.flatten() {
            collect_a_files(&e.path().join("usr/lib/clang"), &mut candidates);
        }
    }
    collect_a_files(&devdir.join("usr/lib/clang"), &mut candidates);
    for p in candidates {
        let is_it = p.to_string_lossy().contains("darwin")
            && p.file_name().and_then(|s| s.to_str()) == Some("libclang_rt.osx.a");
        if is_it {
            return p.parent().map(Path::to_path_buf);
        }
    }
    None
}

fn collect_a_files(dir: &std::path::Path, out: &mut Vec<PathBuf>) {
    if let Ok(rd) = std::fs::read_dir(dir) {
        for e in rd.flatten() {
            let p = e.path();
            if p.is_dir() {
                collect_a_files(&p, out);
            } else if p.extension().and_then(|s| s.to_str()) == Some("a") {
                out.push(p);
            }
        }
    }
}

fn swiftc_available() -> bool {
    Command::new("xcrun")
        .args(["--find", "swift"])
        .output()
        .map(|o| o.status.success())
        .unwrap_or(false)
}

fn tail(text: &str, lines: usize) -> String {
    let all: Vec<&str> = text.lines().collect();
    all[all.len().saturating_sub(lines)..].join("\n")
}

/// 运行构建命令；失败时返回可直接打印的输出尾部。
fn run(cmd: &mut Command) -> Result<(), String> {
    match cmd.output() {
        Ok(out) if out.status.success() => Ok(()),
        Ok(out) => Err(format!(
            "swift build 退出码 {:?}（stdout 尾部）:\n{}\n（stderr 尾部）:\n{}",
            out.status.code(),
            tail(&String::from_utf8_lossy(&out.stdout), 40),
            tail(&String::from_utf8_lossy(&out.stderr), 40),
        )),
        Err(e) => Err(format!("无法执行 {:?}: {e}", cmd.get_program())),
    }
}

/// 在 dir 下递归查找指定文件名（限深，跳过 symlink 防环）。
/// 用于 SPM 产物定位：.build 布局随构建系统（swiftbuild/native）不同。
fn find_file_recursive(dir: &Path, name: &str, depth: u32) -> Option<PathBuf> {
    if depth == 0 {
        return None;
    }
    let entries = std::fs::read_dir(dir).ok()?;
    let mut dirs = vec![];
    for e in entries.flatten() {
        let p = e.path();
        if e.file_name() == name && p.is_file() {
            return Some(p);
        }
        // 不跟随符号链接（.build/release → out/Products/Release 会造成重复遍历）
        if p.is_dir() && !e.file_type().map(|t| t.is_symlink()).unwrap_or(false) {
            dirs.push(p);
        }
    }
    dirs.into_iter()
        .find_map(|d| find_file_recursive(&d, name, depth - 1))
}

/// Embed build provenance, including when this checkout is a linked worktree.
fn workspace_root() -> PathBuf {
    let manifest = PathBuf::from(std::env::var_os("CARGO_MANIFEST_DIR").unwrap());
    manifest.join("../..").canonicalize().unwrap()
}
