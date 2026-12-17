#!/bin/sh
set -eu
atlas_root=$(CDPATH= cd -- "$(dirname -- "$0")/.." && pwd)
cd "$atlas_root"
xcrun swift-format lint --strict desktop/*.swift native/*.swift worker/Package.swift
mkdir -p .local/module-cache .local/checks
swiftc -module-cache-path .local/module-cache desktop/DossierData.swift tests/desktop/check_dossier_contract.swift -o .local/checks/dossier-contract
.local/checks/dossier-contract
swiftc -parse-as-library -target arm64-apple-macos15.0 -module-cache-path .local/module-cache desktop/EngineResources.swift desktop/DossierMapData.swift desktop/DossierMapView.swift tests/desktop/check_map_contract.swift -o .local/checks/map-contract
.local/checks/map-contract
swiftc -parse-as-library -target arm64-apple-macos15.0 -module-cache-path .local/module-cache desktop/EngineResources.swift desktop/EngineProcess.swift desktop/EngineClient.swift desktop/DossierMapData.swift desktop/DossierMapRecovery.swift tests/desktop/check_map_recovery.swift -o .local/checks/map-recovery
.local/checks/map-recovery
swiftc -parse-as-library -module-cache-path .local/module-cache desktop/EngineResources.swift desktop/EngineProcess.swift desktop/EngineClient.swift desktop/DossierData.swift desktop/DossierMapData.swift desktop/DossierAnimalData.swift desktop/DossierPublicationData.swift tests/desktop/check_dossier_projection.swift -o .local/checks/dossier-projection
.local/checks/dossier-projection
swiftc -parse-as-library -module-cache-path .local/module-cache desktop/EngineResources.swift desktop/EngineProcess.swift desktop/EngineClient.swift desktop/DossierData.swift desktop/DossierAnimalData.swift desktop/DossierMapData.swift desktop/DossierPublicationData.swift desktop/DossierConnectionGraph.swift tests/desktop/check_dossier_graph.swift -o .local/checks/dossier-graph
.local/checks/dossier-graph
swiftc -module-cache-path .local/module-cache desktop/EngineResources.swift desktop/EngineProcess.swift desktop/EngineClient.swift tests/desktop/check_engine_client.swift -o .local/checks/engine-client
.local/checks/engine-client
swiftc -module-cache-path .local/module-cache desktop/PipelineStatus.swift tests/desktop/check_pipeline_status.swift -o .local/checks/pipeline-status
.local/checks/pipeline-status
swiftc -O -parse-as-library -module-cache-path .local/module-cache desktop/EngineResources.swift desktop/ModelInstaller.swift desktop/ModelSetup.swift tests/desktop/check_model_setup.swift -o .local/checks/model-setup
.local/checks/model-setup
swiftc -O -parse-as-library -target arm64-apple-macos15.0 -module-cache-path .local/module-cache desktop/EngineResources.swift desktop/EngineProcess.swift desktop/EngineClient.swift desktop/AnalysisAssetSetup.swift tests/desktop/check_analysis_asset_setup.swift -o .local/checks/analysis-asset-setup
.local/checks/analysis-asset-setup
atlas_cloud="desktop/EngineResources.swift desktop/EngineProcess.swift desktop/EngineClient.swift desktop/GeminiClient.swift desktop/KeychainStore.swift desktop/CloudJobs.swift desktop/CloudChecks.swift desktop/CloudModel.swift desktop/DossierText.swift"
for atlas_check in cloud_jobs cloud_checks cloud_flow; do
  # shellcheck disable=SC2086
  swiftc -parse-as-library -target arm64-apple-macos15.0 -module-cache-path .local/module-cache \
    $atlas_cloud tests/desktop/cloud_fakes.swift "tests/desktop/check_$atlas_check.swift" \
    -o ".local/checks/$atlas_check"
  ".local/checks/$atlas_check"
done
# The screens drawn from the made-up run: only compiled here, drawn by hand.
# shellcheck disable=SC2086
swiftc -typecheck -parse-as-library -target arm64-apple-macos15.0 -module-cache-path .local/module-cache \
  $atlas_cloud desktop/CloudSetupView.swift desktop/CloudDossierWindow.swift desktop/CloudQuizView.swift \
  tests/desktop/cloud_fakes.swift tests/desktop/render_cloud.swift
for atlas_check in check_review_refresh check_pilot_launch check_combined_feedback; do
  swiftc -O -D ATLAS_DESKTOP_TEST -parse-as-library -target arm64-apple-macos15.0 \
    -module-cache-path .local/module-cache desktop/*.swift "tests/desktop/$atlas_check.swift" -o ".local/checks/$atlas_check"
  ".local/checks/$atlas_check"
done
