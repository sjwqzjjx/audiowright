#!/bin/bash
# SPDX-License-Identifier: Apache-2.0
# Copyright 2026 The Audiowright Authors
# 把 app/Package.resolved 放进 XcodeGen 刚生成的工程，由 project.yml 的 postGenCommand 调用。
set -euo pipefail
cd "$(dirname "$0")/../app"
for project in *.xcodeproj; do
    [[ -d "$project/project.xcworkspace" ]] || continue
    mkdir -p "$project/project.xcworkspace/xcshareddata/swiftpm"
    cp Package.resolved "$project/project.xcworkspace/xcshareddata/swiftpm/Package.resolved"
done
