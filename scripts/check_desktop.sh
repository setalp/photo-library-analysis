#!/bin/sh
set -eu
atlas_root=$(CDPATH= cd -- "$(dirname -- "$0")/.." && pwd)
cd "$atlas_root"
xcrun swift-format lint --strict desktop/*.swift native/*.swift worker/Package.swift
mkdir -p .local/module-cache .local/checks
swiftc -module-cache-path .local/module-cache desktop/EngineResources.swift desktop/EngineProcess.swift desktop/EngineClient.swift tests/desktop/check_engine_client.swift -o .local/checks/engine-client
.local/checks/engine-client
swiftc -module-cache-path .local/module-cache desktop/PipelineStatus.swift tests/desktop/check_pipeline_status.swift -o .local/checks/pipeline-status
.local/checks/pipeline-status
swiftc -O -parse-as-library -module-cache-path .local/module-cache desktop/EngineResources.swift desktop/ModelInstaller.swift desktop/ModelSetup.swift tests/desktop/check_model_setup.swift -o .local/checks/model-setup
.local/checks/model-setup
swiftc -O -module-cache-path .local/module-cache desktop/ReviewData.swift desktop/DashboardData.swift tests/desktop/check_dashboard.swift -o .local/checks/dashboard
.local/checks/dashboard
for atlas_check in check_review_refresh check_pilot_launch; do
  swiftc -O -D ATLAS_DESKTOP_TEST -parse-as-library -target arm64-apple-macos15.0 \
    -module-cache-path .local/module-cache desktop/*.swift "tests/desktop/$atlas_check.swift" -o ".local/checks/$atlas_check"
  ".local/checks/$atlas_check"
done
