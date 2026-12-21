// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

import AWCore
import Foundation

extension AppSettings {
    /// 火山引擎配好了：地址 + 钥匙串里有 appid 和 access token。
    func volcConfigured(secrets: any SecretStore) -> Bool {
        URL(string: volcEndpoint.trimmingCharacters(in: .whitespaces))?.host != nil
            && secrets.getSecret(name: CredentialName.volcAppID) != nil
            && secrets.getSecret(name: CredentialName.volcToken) != nil
    }

    /// 云端声音能合成：没开“只用本机”，火山配好了，且用户填了每本书的花费上限（不默认不限）、
    /// 单价大于 0（单价为 0 时费用闸门算不出花费，等于没有闸门）。
    func cloudUsable(secrets: any SecretStore) -> Bool {
        !localOnly && cloudSpendLimitMicro != nil && volcPriceMicro > 0 && volcConfigured(secrets: secrets)
    }

    func volcConfig() -> VolcTtsConfig {
        VolcTtsConfig(endpoint: volcEndpoint.trimmingCharacters(in: .whitespaces),
                      cluster: volcCluster.trimmingCharacters(in: .whitespaces),
                      appIdSecretName: CredentialName.volcAppID, tokenSecretName: CredentialName.volcToken,
                      concurrency: 4, timeoutMs: 0, speedRatio: 1.0)
    }

    /// 渲染器的云端选项（凭据不在这里，渲染器按名字从钥匙串取）。
    func cloudRenderOptions(secrets: any SecretStore) -> CloudRenderOptions {
        let ready = cloudSpendLimitMicro != nil && volcPriceMicro > 0 && volcConfigured(secrets: secrets)
        return CloudRenderOptions(volc: ready ? volcConfig() : nil, localOnly: localOnly,
                           priceMicroYuanPer10kChars: volcPriceMicro)
    }
}
