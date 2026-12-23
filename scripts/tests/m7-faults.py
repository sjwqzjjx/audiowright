#!/usr/bin/env python3
# SPDX-License-Identifier: Apache-2.0
# Copyright 2026 The Audiowright Authors
"""只向临时夹具注入错误，不使用真实模型或签名身份。磁盘写满由 App 的 ReleaseDiskFullTests 在小磁盘映像上验证。"""

import base64
import json
import os
from pathlib import Path
import plistlib
import subprocess
import sys
import tempfile
import unittest

ROOT = Path(__file__).resolve().parents[2]
LEGAL = {"ThirdPartyNotices.txt": "app/Audiowright/Legal/ThirdPartyNotices.txt"}
MAIN = "int main(void) { return 0; }"


class ReleaseFaults(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.root = Path(tmp.name)

    def test_download_manifest_requires_weights_and_stable_order(self):
        d = self.root / "models--org--test" / "snapshots" / ("a" * 40)
        d.mkdir(parents=True)
        (d / "config.json").write_text("{}")
        script = ROOT / "scripts/m7-model-manifest.py"
        self.assertNotEqual(subprocess.run([script, d], capture_output=True).returncode, 0)
        (d / ".gitattributes").write_text("*.safetensors filter=lfs")
        (d / "model.safetensors").write_bytes(b"abc")
        result = json.loads(subprocess.check_output([script, d]))
        self.assertEqual(result["files"][1]["sha256"],
                         "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad")
        self.assertEqual(result["repository"], "org/test")
        self.assertEqual(len(result["files"]), 2)
        shared = self.root / "blobs" / "bb" / ("b" * 64)
        shared.parent.mkdir(parents=True)
        (d / "model.safetensors").rename(shared)
        link = d.parent.parent / "blobs" / result["files"][1]["sha256"]
        link.parent.mkdir()
        link.symlink_to(shared)
        (d / "model.safetensors").symlink_to(link)
        (d / "config.json").rename(link.parent / "config")
        (d / "config.json").symlink_to(link.parent / "config")
        (d / "tokenizer.json").write_text("{}")
        self.assertEqual(json.loads(subprocess.check_output([script, d])), result)
        shared.write_bytes(b"bad")
        self.assertNotEqual(subprocess.run([script, d], capture_output=True).returncode, 0)

    def test_release_project_overlay(self):
        # 用无代码的框架目录只验证 XcodeGen 结构，不宣称实际更新通过。
        import runpy
        import shutil
        if not shutil.which("xcodegen"):
            self.skipTest("未安装 XcodeGen")
        generate = runpy.run_path(str(ROOT / "scripts/m7-release-project.py"))["generate"]
        app = self.root / "app"
        app.mkdir()
        (app / "project.yml").write_text("""name: Local
targets:
  Audiowright:
    type: application
    platform: macOS
    settings:
      base:
        PRODUCT_BUNDLE_IDENTIFIER: org.test.app
    dependencies:
      - sdk: AVFoundation.framework
""")
        framework = self.root / "Sparkle.framework"
        (framework / "Resources").mkdir(parents=True)
        (framework / "Sparkle").touch()
        (framework / "Resources/Info.plist").write_bytes(plistlib.dumps({"CFBundleShortVersionString": "2.0"}))
        feed = "https://example.org/appcast.xml"
        key = base64.b64encode(bytes(range(32))).decode()
        for bad, pub in [("http://example.org", key), ("https://name@example.org", key), (feed, "bad")]:
            with self.assertRaises(ValueError):
                generate(app, framework, bad, pub, "1.0", "17")
        generate(app, framework, feed, key, "1.0", "17")
        project = (app / "AudiowrightDistribution.xcodeproj/project.pbxproj").read_text()
        plist = plistlib.loads((app / ".build-xc/Distribution.plist").read_bytes())
        # Sparkle 2.4 起首次询问时会附带“自动下载并安装”，关掉后界面说的“不会自动安装”才成立。
        self.assertIs(plist["SUAllowsAutomaticUpdates"], False)
        for expected in ("Sparkle.framework in Embed Frameworks", "AVFoundation.framework", "Distribution.plist"):
            self.assertIn(expected, project)
        self.assertEqual(plistlib.loads((app / ".build-xc/Distribution.plist").read_bytes())["SUFeedURL"], feed)
        self.assertFalse((app / "Local.xcodeproj").exists())

    def test_update_signature_and_metadata(self):
        # RFC 8032 §7.1 第二组公开测试向量，内容为一个字节。无需签名身份。
        key = bytes.fromhex("3d4017c3e843895a92b70aa74d1b7ebc9c982ccf2ec4968cc0cd55f12af4660c")
        signature = bytes.fromhex("92a009a9f0d4cab8720e820b5f642540a2b27b5416503f8fb3762223ebdb69da"
                                  "085ac1e43e15996e458f3613d0f11d8c387b2eaeb4302aeeb00d291612bb0c00")
        app = self.root / "Test.app"
        (app / "Contents").mkdir(parents=True)
        (app / "Contents/Info.plist").write_bytes(plistlib.dumps(dict(
            CFBundleVersion="17", CFBundleShortVersionString="1.2", SUFeedURL="https://example.org/appcast.xml",
            SUPublicEDKey=base64.b64encode(key).decode())))
        feed = self.root / "appcast.xml"
        payload = self.root / "Test.zip"
        payload.write_bytes(b"r")
        xml = f"""<rss xmlns:sparkle="http://www.andymatuschak.org/xml-namespaces/sparkle">
          <channel><item><sparkle:version>17</sparkle:version>
          <sparkle:shortVersionString>1.2</sparkle:shortVersionString>
          <enclosure url="https://example.org/Test.zip" length="1"
          sparkle:edSignature="{base64.b64encode(signature).decode()}"/></item></channel></rss>"""
        tool = self.root / "check-update"
        subprocess.run(["swiftc", ROOT / "scripts/m7-check-update.swift", "-o", tool], check=True)
        command = [tool, app, feed, payload]
        for bad in [xml.replace("https:", "http:"), xml.replace(">17<", ">18<"),
                    xml.replace('length="1"', 'length="2"')]:
            feed.write_text(bad)
            self.assertNotEqual(subprocess.run(command, capture_output=True).returncode, 0)
        feed.write_text(xml)
        subprocess.run(command, check=True)
        payload.write_bytes(b"s")
        self.assertNotEqual(subprocess.run(command, capture_output=True).returncode, 0)

    def make_app(self, binary=b"fixture"):
        """结构完整的最小 App；binary 可以换成真实的可执行文件。"""
        app = self.root / "Audiowright.app"
        bundle = app / "Contents"
        xpc = bundle / "XPCServices/InferenceService.xpc/Contents"
        for parent, exe in [(bundle, "Audiowright"), (xpc, "InferenceService")]:
            (parent / "MacOS").mkdir(parents=True)
            (parent / "Info.plist").write_bytes(plistlib.dumps(dict(
                CFBundleExecutable=exe, CFBundleIdentifier=f"org.test.{exe}", CFBundlePackageType="APPL")))
            self.executable(parent / "MacOS" / exe, binary)
        self.executable(xpc / "MacOS/aw-tts-worker", binary)
        metal = xpc / "Resources/mlx-swift_Cmlx.bundle/Contents/Resources/default.metallib"
        metal.parent.mkdir(parents=True)
        metal.write_bytes(b"fixture")
        (bundle / "Resources").mkdir()
        for name in ("LICENSE", "NOTICE", "ThirdPartyNotices.txt"):
            (bundle / "Resources" / name).write_bytes((ROOT / LEGAL.get(name, name)).read_bytes())
        return app, bundle, xpc

    def executable(self, path, data):
        path.write_bytes(data)
        path.chmod(0o755)

    def compile(self, name, target="14.0", source=MAIN, flags=()):
        code = self.root / f"{name}.c"
        code.write_text(source)
        output = self.root / name
        subprocess.run(["xcrun", "clang", f"-mmacosx-version-min={target}", code, "-o", output, *flags], check=True)
        return output.read_bytes()

    def linked(self, name, library, *flags, weak=False):
        """编译一个依赖 library 的可执行文件；library 是写进依赖表的路径。返回两者的内容。"""
        stub = self.compile("stub.dylib", source="int stub(void) { return 1; }",
                            flags=["-dynamiclib", "-install_name", library])
        return self.compile(name, source="int stub(void); int main(void) { return stub(); }",
                            flags=["-Wl,-weak_library," + str(self.root / "stub.dylib") if weak
                                   else self.root / "stub.dylib", *flags]), stub

    def assert_rejected(self, app, text, **extra):
        result = self.inspect(app, **extra)
        self.assertNotEqual(result.returncode, 0, f"应当拦下：{text}")
        self.assertIn(text, result.stderr)
        return result

    def inspect(self, app, **extra):
        return subprocess.run([ROOT / "scripts/m7-package.sh", "inspect", app], capture_output=True, text=True,
                              env={**os.environ, **extra})

    def test_packaging_rejects_incomplete_or_private_bundle(self):
        app, bundle, xpc = self.make_app()
        self.assertEqual(self.inspect(app).returncode, 0, self.inspect(app).stderr)
        metal = xpc / "Resources/mlx-swift_Cmlx.bundle/Contents/Resources/default.metallib"
        for path in [metal, bundle / "Resources/ThirdPartyNotices.txt", bundle / "Resources/LICENSE"]:
            data = path.read_bytes()
            path.unlink()
            self.assertNotEqual(self.inspect(app).returncode, 0, path.name)
            path.write_bytes(data)
        ace = xpc / "MacOS/ace-lm"
        self.executable(ace, b"fixture")
        self.assertNotEqual(self.inspect(app).returncode, 0)
        ace.unlink()
        tests = bundle / "Tests.xctest"
        tests.mkdir()
        self.assertNotEqual(self.inspect(app).returncode, 0)
        tests.rmdir()
        (bundle / "dummy.safetensors").write_bytes(b"fixture")
        self.assertNotEqual(self.inspect(app).returncode, 0)

    def test_packaging_rejects_local_paths_in_any_file(self):
        app, bundle, xpc = self.make_app()
        home = str(Path.home())
        samples = {
            xpc / "MacOS/aw-tts-worker": b"\0" + home.encode() + b"/src/main.rs\0",
            bundle / "Resources/notes.json": b'{"p": "/Users/someone-else/x"}',
            bundle / "Resources/disk.txt": b"/Volumes" + b"/disk/x",
        }
        for path, data in samples.items():
            old = path.read_bytes() if path.exists() else None
            path.write_bytes(b"fixture" + data)
            result = self.inspect(app)
            self.assertNotEqual(result.returncode, 0, path.name)
            self.assertIn(path.name, result.stderr)
            # 报告本身也不能把路径打出来。
            self.assertNotIn(home, result.stderr)
            path.write_bytes(old) if old is not None else path.unlink()
        # 构建时替换出来的固定前缀是允许的。
        (bundle / "Resources/ok.txt").write_text("/home/x/src/lib.rs /Users/Shared/x")
        self.assertEqual(self.inspect(app).returncode, 0, self.inspect(app).stderr)

    def test_packaging_rejects_newer_minimum_system(self):
        app, _, xpc = self.make_app(self.compile("ok"))
        self.assertEqual(self.inspect(app).returncode, 0, self.inspect(app).stderr)
        self.executable(xpc / "MacOS/aw-sfx-worker", self.compile("new", "15.0"))
        result = self.inspect(app)
        self.assertNotEqual(result.returncode, 0)
        self.assertIn("aw-sfx-worker（15.0）", result.stderr)

    def test_signing_gives_each_component_only_what_it_needs(self):
        app, bundle, xpc = self.make_app(self.compile("tool"))
        sign = [ROOT / "scripts/m7-sign.sh", app]
        subprocess.run([*sign, "-"], check=True, capture_output=True)

        def entitlements(path):
            raw = subprocess.run(["codesign", "-d", "--entitlements", "-", "--xml", path], capture_output=True).stdout
            return plistlib.loads(raw) if raw.strip() else {}
        self.assertEqual(entitlements(app), {"com.apple.security.device.audio-input": True})
        self.assertEqual(entitlements(xpc / "MacOS/aw-tts-worker"), {"com.apple.security.cs.disable-library-validation": True})
        self.assertEqual(entitlements(xpc.parent), {})
        for path in [app, xpc.parent, xpc / "MacOS/aw-tts-worker"]:
            info = subprocess.run(["codesign", "-dvv", path], capture_output=True, text=True).stderr
            self.assertRegex(info, r"flags=\S*runtime")
        # 多出一个没有纳入签名顺序的可执行文件，核对必须失败，不能悄悄放行。
        extra = bundle / "MacOS/extra-tool"
        self.executable(extra, self.compile("extra"))
        result = subprocess.run([*sign, "-"], capture_output=True, text=True)
        self.assertNotEqual(result.returncode, 0)

    def test_locally_signed_worker_can_load_embedded_library(self):
        # 临时签名没有 Team ID，硬化运行时会拒绝加载包内的库。macOS 26 之前工作进程就靠它启动。
        app, _, xpc = self.make_app(self.compile("tool"))
        (xpc / "Frameworks").mkdir()
        binary, stub = self.linked("worker", "@rpath/libstub.dylib", "-Wl,-rpath,@executable_path/../Frameworks")
        worker = xpc / "MacOS/aw-tts-worker"
        self.executable(worker, binary)
        (xpc / "Frameworks/libstub.dylib").write_bytes(stub)
        result = subprocess.run([ROOT / "scripts/m7-sign.sh", app, "-"], capture_output=True, text=True)
        self.assertEqual(result.returncode, 0, result.stderr)
        run = subprocess.run([worker], capture_output=True, text=True)
        self.assertEqual(run.returncode, 1, run.stderr)

    def test_distribution_needs_exact_identity_and_complete_sparkle(self):
        app, bundle, _ = self.make_app(self.compile("tool"))
        sign = [ROOT / "scripts/m7-sign.sh", app]
        for identity, message in [("Developer ID Application: Nobody", "格式"),
                                  ("Developer ID Application: Nobody (ZZZZZZZZZZ)", "实际 0 个")]:
            result = subprocess.run([*sign, identity], capture_output=True, text=True)
            self.assertNotEqual(result.returncode, 0)
            self.assertIn(message, result.stderr)
        (bundle / "Frameworks/Sparkle.framework").mkdir(parents=True)
        result = subprocess.run([*sign, "-"], capture_output=True, text=True)
        self.assertNotEqual(result.returncode, 0)
        self.assertIn("Sparkle", result.stderr)

    def embed(self, tools, mode, target="14.0"):
        """用临时副本运行嵌入脚本，摘要表和工具都在临时目录。"""
        work = self.root / "embed"
        for name in ["scripts/m7-optional-tools.py", "spikes/music/embed-generation.sh"]:
            (work / name).parent.mkdir(parents=True, exist_ok=True)
            (work / name).write_bytes((ROOT / name).read_bytes())
        (work / "release").mkdir(exist_ok=True)
        lock = work / "release/optional-tools.json"
        if not lock.exists():
            lock.write_text(json.dumps({"ace": {"files": {}}, "sfx": {"files": {}}}))
        env = {**os.environ, "TARGET_BUILD_DIR": str(work / "out"), "EXECUTABLE_FOLDER_PATH": "MacOS",
               "FRAMEWORKS_FOLDER_PATH": "Frameworks", "AW_ACE_BUILD": str(tools / "none"),
               "AW_SFX_WORKER": str(tools / "sfx-spike"), "MACOSX_DEPLOYMENT_TARGET": target,
               "AW_OPTIONAL_TOOLS": mode}
        result = subprocess.run(["/bin/bash", work / "spikes/music/embed-generation.sh"], env=env,
                                capture_output=True, text=True)
        return result, (work / "out/MacOS/aw-sfx-worker").exists(), work

    def test_optional_tools_need_known_digest_and_system(self):
        tools = self.root / "tools"
        tools.mkdir()
        self.executable(tools / "sfx-spike", self.compile("sfx", "15.0", flags=["-Wl,-headerpad_max_install_names"]))
        result, embedded, work = self.embed(tools, "auto")
        self.assertEqual((result.returncode, embedded), (0, False))
        self.assertIn("未登记", result.stdout)
        subprocess.run([sys.executable, "-I", work / "scripts/m7-optional-tools.py", "record", "sfx", tools], check=True)
        # 摘要已登记但最低系统过高：本机开发提示后嵌入，要求随发行包分发时失败。
        result, embedded, _ = self.embed(tools, "auto")
        self.assertEqual((result.returncode, embedded), (0, True))
        self.assertIn("warning: sfx：最低系统高于", result.stdout)
        loads = subprocess.check_output(["otool", "-l", work / "out/MacOS/aw-sfx-worker"], text=True)
        self.assertIn("@executable_path/../Frameworks", loads, "音效工具也要能找到包内的 Swift 兼容库")
        result, embedded, _ = self.embed(tools, "require", "15.0")
        self.assertNotEqual(result.returncode, 0, "缺少另一组工具时 require 应失败")
        result, embedded, _ = self.embed(tools, "off")
        self.assertEqual((result.returncode, embedded), (0, False), "off 必须清掉上次嵌入的工具")
        with (tools / "sfx-spike").open("ab") as handle:
            handle.write(b"x")
        result, embedded, _ = self.embed(tools, "auto")
        self.assertEqual((result.returncode, embedded), (0, False))

    def test_summary_separates_skipped_from_passed(self):
        log = self.root / "log.txt"
        script = ROOT / "scripts/m7-test-summary.py"
        for text, wanted in [
            ("test result: ok. 5 passed; 0 failed; 2 ignored; 0 measured\ntest result: ok. 1 passed; 0 failed; 0 ignored\n", "6\t2\t0"),
            ("Executed 4 tests, with 1 test skipped and 0 failures (0 unexpected)\n", "3\t1\t0"),
            ("➜ Test a() skipped.\n✔ Test run with 3 tests in 1 suite passed\n", "2\t1\t0"),
            ("Ran 7 tests in 1.0s\n\nOK (skipped=7)\n", "0\t7\t0"),
            ("没有汇总\n", "0\t0\t0"),
        ]:
            log.write_text(text)
            self.assertEqual(subprocess.check_output([script, "log", log], text=True).strip(), wanted)

    def test_packaging_resolves_every_library_inside_bundle_or_old_system(self):
        rpath = "-Wl,-rpath,@executable_path/../Frameworks"
        app, _, xpc = self.make_app(self.compile("plain"))
        worker, frameworks = xpc / "MacOS/aw-tts-worker", xpc / "Frameworks"
        frameworks.mkdir()
        # 包里没有的库；@rpath、绝对路径、@executable_path 三种写法都要拦。
        for library in ("@rpath/libnope.dylib", "/opt/tools/libnope.dylib", "@executable_path/libnope.dylib"):
            binary, stub = self.linked("missing", library, rpath)
            self.executable(worker, binary)
            self.assert_rejected(app, "libnope.dylib")
        # 开发机的 /usr/lib/swift 里有，但只有 26 以后的系统才有，不能算数。
        span = "@rpath/libswiftCompatibilitySpan.dylib"
        binary, stub = self.linked("span", span, "-Wl,-rpath,/usr/lib/swift", rpath)
        self.executable(worker, binary)
        self.assert_rejected(app, "libswiftCompatibilitySpan.dylib")
        # 嵌进包里、从自己的 rpath 找得到就放行；找的位置不对仍要拦。
        (frameworks / "libswiftCompatibilitySpan.dylib").write_bytes(stub)
        self.assertEqual(self.inspect(app).returncode, 0, self.inspect(app).stderr)
        self.executable(worker, self.linked("wrong", span, "-Wl,-rpath,@executable_path/../lib")[0])
        self.assert_rejected(app, "libswiftCompatibilitySpan.dylib")
        # 系统库也要在最低系统里就有。弱链接缺了只是对应功能不可用，不拦。
        late = "/usr/lib/swift/libswiftSynchronization.dylib"
        self.executable(worker, self.linked("late", late)[0])
        self.assert_rejected(app, "libswiftSynchronization.dylib")
        self.executable(worker, self.linked("weak", late, weak=True)[0])
        self.assertEqual(self.inspect(app).returncode, 0, self.inspect(app).stderr)
        self.executable(worker, self.linked("kit", "/System/Library/Frameworks/FutureKit.framework/Versions/A/FutureKit")[0])
        self.assert_rejected(app, "FutureKit")
        # 嵌入的库自己缺依赖，同样起不来。
        self.executable(worker, self.linked("outer", "@rpath/libouter.dylib", rpath)[0])
        self.linked("unused", "@rpath/libinner.dylib")
        self.compile("libouter.dylib", source="int stub(void); int outer(void) { return stub(); }",
                     flags=["-dynamiclib", "-install_name", "@rpath/libouter.dylib", self.root / "stub.dylib"])
        (frameworks / "libouter.dylib").write_bytes((self.root / "libouter.dylib").read_bytes())
        self.assert_rejected(app, "libinner.dylib")

    def test_packaging_rejects_wide_paths_temporary_folders_and_user_name(self):
        app, bundle, _ = self.make_app()
        target = bundle / "Resources/data.bin"
        home = str(Path.home())
        for data in [home.encode("utf-16-le"), home.encode("utf-16-be"), "/Users/someone-else/x".encode("utf-16-le"),
                     b"/private" + b"/tmp/build/x.o", b"/private" + b"/var/folders/ab/c1/T/x", b"/var" + b"/folders/ab/c1/T/x"]:
            target.write_bytes(b"\0\1" + data + b"\0")
            self.assertNotIn(home, self.assert_rejected(app, "data.bin").stderr)
        # 只有用户名、没有完整路径也要拦；名字嵌在别的单词里不算。
        for data in [b"built by zhangsan on host", "zhangsan".encode("utf-16-le")]:
            target.write_bytes(data)
            self.assert_rejected(app, "data.bin", LOGNAME="zhangsan")
        target.write_bytes(b"xzhangsany")
        self.assertEqual(self.inspect(app, LOGNAME="zhangsan").returncode, 0)
        self.assertEqual(self.inspect(app, LOGNAME="runner").returncode, 0)

    def test_packaging_rejects_hollow_legal_texts(self):
        app, bundle, _ = self.make_app()
        for name in ("LICENSE", "NOTICE", "ThirdPartyNotices.txt"):
            path = bundle / "Resources" / name
            data = path.read_bytes()
            for bad in (b"x", data[:len(data) // 2]):
                path.write_bytes(bad)
                self.assert_rejected(app, name)
            path.write_bytes(data)
        self.assertEqual(self.inspect(app).returncode, 0, self.inspect(app).stderr)

    def distribution_app(self):
        app, bundle, xpc = self.make_app(self.compile("tool"))
        (bundle / "Frameworks/Sparkle.framework").mkdir(parents=True)
        info = plistlib.loads((bundle / "Info.plist").read_bytes()) | {
            "SUFeedURL": "https://example.org/appcast.xml", "SUPublicEDKey": base64.b64encode(bytes(32)).decode(),
            "SUAllowsAutomaticUpdates": False, "CFBundleShortVersionString": "1.0", "CFBundleVersion": "17"}
        (bundle / "Info.plist").write_bytes(plistlib.dumps(info))
        notices = bundle / "Resources/ThirdPartyNotices.txt"
        notices.write_text(notices.read_text().replace("- zstd ", "- Sparkle 2\n  文本：[1]\n- zstd ", 1))
        return app, bundle, info

    def test_distribution_bundle_needs_updater_configuration(self):
        app, bundle, info = self.distribution_app()

        def check():
            return subprocess.run([sys.executable, "-I", ROOT / "scripts/m7-check-bundle.py", app, "distribution"],
                                  capture_output=True, text=True)
        self.assertEqual(check().returncode, 0, check().stderr)
        plist = bundle / "Info.plist"
        for change, message in [
            ({"SUFeedURL": ""}, "更新地址"), ({"SUFeedURL": "http://example.org/a.xml"}, "更新地址"),
            ({"SUFeedURL": "https://a:b@example.org/a.xml"}, "更新地址"),
            ({"SUPublicEDKey": ""}, "公钥"), ({"SUPublicEDKey": base64.b64encode(bytes(31)).decode()}, "公钥"),
            ({"SUPublicEDKey": "不是编码"}, "公钥"),
            ({"SUAllowsAutomaticUpdates": True}, "自动安装"), ({"SUAutomaticallyUpdate": True}, "自动安装"),
            ({"CFBundleVersion": ""}, "版本"), ({"CFBundleShortVersionString": ""}, "版本"),
        ]:
            plist.write_bytes(plistlib.dumps(info | change))
            result = check()
            self.assertNotEqual(result.returncode, 0, change)
            self.assertIn(message, result.stderr)
        plist.write_bytes(plistlib.dumps({k: v for k, v in info.items() if k != "SUAllowsAutomaticUpdates"}))
        self.assertIn("自动安装", check().stderr)
        plist.write_bytes(plistlib.dumps(info))
        (bundle / "Resources/ThirdPartyNotices.txt").write_bytes((ROOT / LEGAL["ThirdPartyNotices.txt"]).read_bytes())
        self.assertIn("没有 Sparkle", check().stderr)
        # 多了 Sparkle 也不能少掉别的条目或许可正文。
        full = (ROOT / LEGAL["ThirdPartyNotices.txt"]).read_text().replace("- zstd ", "- Sparkle 2\n  文本：[1]\n- zstd ", 1)
        for bad in (full.replace("- zstd ", "- 删掉 ", 1), full.replace("[1] ---", "[一] ---", 1)):
            self.assertNotEqual(bad, full)
            (bundle / "Resources/ThirdPartyNotices.txt").write_text(bad)
            self.assertIn("ThirdPartyNotices.txt 不完整", check().stderr)
        (bundle / "Resources/ThirdPartyNotices.txt").write_bytes((ROOT / LEGAL["ThirdPartyNotices.txt"]).read_bytes())
        (bundle / "Frameworks/Sparkle.framework").rmdir()
        self.assertIn("缺少 Sparkle", check().stderr)

    def test_signature_check_compares_every_property(self):
        # 用 codesign 的输出文本直接验证判断；真实的时间戳要有 Developer ID 才能取得。
        import runpy
        problem = runpy.run_path(str(ROOT / "scripts/m7-check-signature.py"))["problem"]
        team, wanted = "ABCDE12345", {"com.apple.security.device.audio-input": True}
        good = ("CodeDirectory v=20500 size=1 flags=0x10000(runtime) hashes=1+7 location=embedded\n"
                "Timestamp=1 Jan 2026 at 10:00:00\nTeamIdentifier=ABCDE12345\n")
        main, worker = "Contents/MacOS/Audiowright", "Contents/XPCServices/InferenceService.xpc/Contents/MacOS/aw-tts-worker"
        self.assertIsNone(problem(main, good, wanted, team, wanted))
        self.assertIsNone(problem(worker, good, {}, team, wanted))
        for name, info, actual, text in [
            (main, good, {}, "entitlement"), (worker, good, wanted, "entitlement"),
            (main, good, wanted | {"com.apple.security.cs.disable-library-validation": True}, "entitlement"),
            (main, good.replace("ABCDE12345", "ZZZZZ12345"), wanted, "Team ID"),
            (main, good.replace("Timestamp=", "Signed Time="), wanted, "时间戳"),
            (main, good.replace("(runtime)", "(none)"), wanted, "硬化运行时"),
            ("Contents/Frameworks/Sparkle.framework/Versions/B/XPCServices/Downloader.xpc/Contents/MacOS/Downloader",
             good, wanted, "entitlement"),
        ]:
            self.assertIn(text, problem(name, info, actual, team, wanted) or "没有报错")
        self.assertIsNone(problem(main, good.replace("ABCDE12345", "not set").replace("Timestamp=", "Signed Time="),
                                  wanted, "not set", wanted), "临时签名没有时间戳")
        # 这项例外只给本机验证用的临时签名，正式签名带上就要拦。
        loose = {"com.apple.security.cs.disable-library-validation": True}
        self.assertIn("entitlement", problem(worker, good, loose, team, wanted) or "没有报错")
        self.assertIsNone(problem(worker, good.replace("ABCDE12345", "not set"), loose, "not set", wanted))
        self.assertIn("entitlement", problem(worker, good.replace("ABCDE12345", "not set"), {}, "not set", wanted) or "")

    def test_signature_check_reads_real_files(self):
        app, _, xpc = self.make_app(self.compile("tool"))
        subprocess.run([ROOT / "scripts/m7-sign.sh", app, "-"], check=True, capture_output=True)
        entitlements = ROOT / "app/Audiowright.entitlements"
        check = [sys.executable, "-I", ROOT / "scripts/m7-check-signature.py", app]

        def run(team="not set"):
            return subprocess.run([*check, team, entitlements], capture_output=True, text=True)
        self.assertEqual(run().returncode, 0, run().stderr)
        self.assertIn("Team ID", run("ABCDE12345").stderr)
        worker = xpc / "MacOS/aw-tts-worker"

        def resign(*flags):
            # 外层记着内层的摘要，要一起重签，才轮得到检查内层的属性。
            for path, extra in [(worker, flags), (xpc.parent, ["--options", "runtime"]),
                                (app, ["--options", "runtime", "--entitlements", entitlements])]:
                subprocess.run(["codesign", "--force", *extra, "-s", "-", path], check=True, capture_output=True)
        resign("--options", "runtime", "--entitlements", entitlements)
        self.assertIn("entitlement", run().stderr)
        resign()
        self.assertIn("硬化运行时", run().stderr)
        self.executable(worker, b"\xcf\xfa\xed\xfe" + bytes(64))
        self.assertIn("签名无效", run().stderr)

    def test_signing_covers_embedded_libraries_and_sparkle(self):
        app, bundle, xpc = self.make_app(self.compile("tool"))
        (xpc / "Frameworks").mkdir()
        library = self.compile("lib.dylib", source="int x;", flags=["-dynamiclib", "-install_name", "@rpath/lib.dylib"])
        (xpc / "Frameworks/libswiftCompatibilitySpan.dylib").write_bytes(library)
        base = bundle / "Frameworks/Sparkle.framework/Versions/B"
        network = {"com.apple.security.network.client": True}
        (base / "Resources").mkdir(parents=True)
        (base / "Resources/Info.plist").write_bytes(plistlib.dumps(dict(
            CFBundleExecutable="Sparkle", CFBundleIdentifier="org.test.Sparkle", CFBundlePackageType="FMWK")))
        (base / "Sparkle").write_bytes(library)
        self.executable(base / "Autoupdate", self.compile("tool"))
        nested = [base / "Updater.app", base / "XPCServices/Installer.xpc", base / "XPCServices/Downloader.xpc"]
        for item in nested:
            (item / "Contents/MacOS").mkdir(parents=True)
            (item / "Contents/Info.plist").write_bytes(plistlib.dumps(dict(
                CFBundleExecutable=item.stem, CFBundleIdentifier=f"org.test.{item.stem}", CFBundlePackageType="XPC!")))
            self.executable(item / "Contents/MacOS" / item.stem, self.compile("tool"))
        rights = self.root / "network.plist"
        rights.write_bytes(plistlib.dumps(network))
        subprocess.run(["codesign", "--force", "-s", "-", "--entitlements", rights, nested[2]], check=True, capture_output=True)
        framework = base.parents[1]
        (framework / "Versions/Current").symlink_to("B")
        for name in ("Sparkle", "Resources", "Autoupdate", "Updater.app", "XPCServices"):
            (framework / name).symlink_to(f"Versions/Current/{name}")
        result = subprocess.run([ROOT / "scripts/m7-sign.sh", app, "-"], capture_output=True, text=True)
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertIn("9 个可执行文件", result.stdout)
        raw = subprocess.check_output(["codesign", "-d", "--entitlements", "-", "--xml", nested[2]], stderr=subprocess.DEVNULL)
        self.assertEqual(plistlib.loads(raw), network, "Downloader 自带的网络权限要保留")

    def test_xcresult_needs_registered_skips_and_some_tests(self):
        bin_dir = self.root / "bin"
        bin_dir.mkdir()
        (self.root / "tree.json").write_text("{}")
        self.executable(bin_dir / "xcrun", f"#!/bin/sh\ncat '{self.root}/tree.json'\n".encode())
        listing = self.root / "skips.txt"
        listing.write_text("# 说明\nSuite/testKnown\t需要模型\n")

        def run(cases):
            tests = [{"nodeType": "Test Case", "name": f"{name}()", "result": result} for name, result in cases]
            (self.root / "tree.json").write_text(json.dumps({"testNodes": [
                {"nodeType": "Test Suite", "name": "Suite", "children": tests}]}))
            return subprocess.run([sys.executable, "-I", ROOT / "scripts/m7-test-summary.py", "xcresult", self.root, listing],
                                  capture_output=True, text=True, env={**os.environ, "PATH": f"{bin_dir}:{os.environ['PATH']}"})
        good = run([("testA", "Passed"), ("testKnown", "Skipped")])
        self.assertEqual(good.returncode, 0, good.stderr)
        self.assertIn("通过 1，跳过 1，失败 0", good.stdout)
        for cases, text in [([("testA", "Passed"), ("testNew", "Skipped")], "未登记"), ([], "没有运行任何测试"),
                            ([("testKnown", "Skipped")], "没有运行任何测试"), ([("testA", "Failed")], "有失败")]:
            result = run(cases)
            self.assertNotEqual(result.returncode, 0, cases)
            self.assertIn(text, result.stderr)

    def test_log_skips_must_be_registered(self):
        log, listing = self.root / "log.txt", self.root / "skips.txt"
        listing.write_text("AWInference/known\t需要模型\nRust/slow_book\t压力测试\n")

        def run(suite, text):
            log.write_text(text)
            return subprocess.run([sys.executable, "-I", ROOT / "scripts/m7-test-summary.py", "skips", log, listing, suite],
                                  capture_output=True, text=True)
        tail = "✔ Test run with 3 tests in 1 suite passed after 1 seconds.\n"
        self.assertEqual(run("AWInference", "➜ Test known() skipped.\n" + tail).returncode, 0)
        self.assertEqual(run("AWInference", tail).returncode, 0)
        for suite, text, name in [
            ("AWInference", "➜ Test fresh() skipped.\n" + tail, "fresh"),
            ("AWInference", '➜ Test "中文名" skipped: "原因"\n' + tail, "中文名"),
            ("Rust", "test slow_book ... ignored, 说明\ntest other::late ... ignored\n", "other::late"),
            ("下载与存储", "Test Case '-[ReleaseTests.A testX]' skipped (0.1 seconds).\n", "A/testX"),
        ]:
            result = run(suite, text)
            self.assertNotEqual(result.returncode, 0, name)
            self.assertIn(name, result.stderr)

    def test_matrix_marks_skipped_groups(self):
        work = self.root / "matrix"
        (work / "scripts/tests").mkdir(parents=True)
        (work / "core").mkdir()
        for name in ("scripts/m7-matrix.sh", "scripts/m7-test-summary.py"):
            (work / name).write_bytes((ROOT / name).read_bytes())
        self.executable(work / "scripts/m7-swift-test.sh", b"#!/bin/sh\necho 'Executed 2 tests, with 0 failures'\n")
        (work / "scripts/tests/m7-faults.py").write_text("print('Ran 1 test in 0.1s')\n")
        # 迁移一组全被忽略，计费一组有忽略，双声道一组失败，其余通过。
        (work / "bin").mkdir()
        self.executable(work / "bin/cargo", b"""#!/bin/sh
case "$*" in
  *history_safety*) echo 'test result: ok. 0 passed; 0 failed; 3 ignored; 0 measured' ;;
  *billing*) echo 'test result: ok. 2 passed; 0 failed; 1 ignored; 0 measured' ;;
  *stereo*) if [ -n "$STUB_FAIL" ]; then echo 'test result: FAILED. 0 passed; 1 failed; 0 ignored'; exit 1; fi
     echo 'test result: ok. 1 passed; 0 failed; 0 ignored' ;;
  *) echo 'test result: ok. 1 passed; 0 failed; 0 ignored' ;;
esac
""")

        def run(name, **extra):
            env = {**os.environ, "PATH": f"{work}/bin:{os.environ['PATH']}", "AW_M7_STRICT": "0", **extra}
            result = subprocess.run(["/bin/bash", work / "scripts/m7-matrix.sh", self.root / name], env=env, capture_output=True)
            rows = [line.split("\t") for line in (self.root / name / "results.tsv").read_text().splitlines()]
            return result.returncode, {row[0]: row[1] for row in rows if len(row) == 6}
        code, status = run("loose")
        self.assertEqual((status["migration"], status["billing"], status["replay"]), ("SKIP", "PARTIAL", "PASS"))
        self.assertEqual(code, 0)
        self.assertEqual(run("strict", AW_M7_STRICT="1")[0], 1, "严格模式下跳过也算失败")
        code, status = run("fail", STUB_FAIL="1")
        self.assertEqual((code, status["stereo"]), (1, "FAIL"))


if __name__ == "__main__":
    unittest.main()
