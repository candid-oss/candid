import Foundation

// Provider discovery requests and capability parsing. Model inference runs in the core.
enum WireURL {
    /// `base + path`, tolerating a trailing slash and a base that already ends in the version segment.
    static func join(_ base: String, _ path: String) -> URL? {
        var b = base.trimmingCharacters(in: .whitespaces)
        while b.hasSuffix("/") { b.removeLast() }
        var p = path
        if p.hasPrefix("/v1/"), b.hasSuffix("/v1") { p.removeFirst(3) }
        return URL(string: b + p)
    }
}

func jsonObject(_ data: Data) -> [String: Any]? { (try? JSONSerialization.jsonObject(with: data)) as? [String: Any] }
private func int(_ any: Any?) -> Int? { (any as? NSNumber).map { Int(truncating: $0) } }

func errorMessage(from data: Data) -> String {
    if let o = jsonObject(data) {
        if let e = o["error"] as? [String: Any], let m = e["message"] as? String { return m }
        if let e = o["error"] as? String { return e }
        if let m = o["message"] as? String { return m }
    }
    return String(data: data.prefix(200), encoding: .utf8) ?? ""
}

protocol WireFormat {
    static func modelsRequest(provider: AIProvider, apiKey: String?) throws -> URLRequest
    static func parseModels(_ data: Data, providerID: String) throws -> [AIModel]
}

func baseRequest(url: URL?, method: String, provider: AIProvider, body: Data?, timeout: TimeInterval = 120) throws -> URLRequest {
    guard let url else { throw ConfigError.invalidBaseURL(provider.baseURL) }
    var r = URLRequest(url: url, timeoutInterval: timeout)
    r.httpMethod = method
    for (k, v) in provider.headers { r.setValue(v, forHTTPHeaderField: k) }
    if let body { r.httpBody = body; r.setValue("application/json", forHTTPHeaderField: "Content-Type") }
    return r
}

// MARK: - OpenAI Chat Completions (LM Studio, Ollama /v1, vLLM, OpenRouter, OpenAI)

enum OpenAIChatWire: WireFormat {
    /// Ollama's native kind talks to its OpenAI-compatible endpoint under `/v1`.
    static func v1Base(_ provider: AIProvider) -> String {
        var b = provider.baseURL.trimmingCharacters(in: .whitespaces)
        while b.hasSuffix("/") { b.removeLast() }
        if provider.api == .ollama, !b.hasSuffix("/v1") { b += "/v1" }
        return b
    }

    static func modelsRequest(provider: AIProvider, apiKey: String?) throws -> URLRequest {
        var r = try baseRequest(url: WireURL.join(v1Base(provider), "/models"), method: "GET", provider: provider, body: nil, timeout: 15)
        if let apiKey, !apiKey.isEmpty { r.setValue("Bearer \(apiKey)", forHTTPHeaderField: "Authorization") }
        return r
    }

    /// Reads whatever the server volunteers: OpenRouter (context_length, supported_parameters, architecture, pricing),
    /// LM Studio (max_context_length, type, capabilities), vLLM (max_model_len). Everything absent stays nil.
    static func parseModels(_ data: Data, providerID: String) throws -> [AIModel] {
        guard let o = jsonObject(data), let list = o["data"] as? [[String: Any]] else { throw AIError.decoding("no data[] in /models") }
        let stamp = nowMs()
        return list.compactMap { m -> AIModel? in
            guard let id = m["id"] as? String else { return nil }
            var model = AIModel(providerID: providerID, modelID: id, displayName: (m["name"] as? String).flatMap { $0 == id ? nil : $0 }, probedMs: stamp)
            model.contextWindow = int(m["context_length"]) ?? int(m["max_context_length"]) ?? int(m["max_model_len"]) ?? int(m["context_window"])
            if let top = m["top_provider"] as? [String: Any] { model.maxOutput = int(top["max_completion_tokens"]) }
            if let params = m["supported_parameters"] as? [String] {
                model.supportsTools = params.contains("tools")
                model.supportsJSONSchema = params.contains("structured_outputs") || params.contains("response_format")
            }
            if let caps = m["capabilities"] as? [String], model.supportsTools == nil { model.supportsTools = caps.contains("tool_use") || caps.contains("tools") }
            var modalities = ["text"]
            if let inputs = (m["architecture"] as? [String: Any])?["input_modalities"] as? [String] {
                modalities = inputs.isEmpty ? ["text"] : inputs; model.modalitiesDeclared = true
            } else if let type = m["type"] as? String, ["vlm", "llm"].contains(type) {
                modalities = type == "vlm" ? ["text", "image"] : ["text"]; model.modalitiesDeclared = true
            }
            model.modalities = modalities
            if let pricing = m["pricing"] as? [String: Any], let prompt = (pricing["prompt"] as? String).flatMap(Double.init),
               let completion = (pricing["completion"] as? String).flatMap(Double.init), prompt > 0 || completion > 0 {
                model.cost = ModelCost(perMtok: .init(input: prompt * 1e6, output: completion * 1e6,
                                                      cacheRead: (pricing["input_cache_read"] as? String).flatMap(Double.init).map { $0 * 1e6 },
                                                      cacheWrite: (pricing["input_cache_write"] as? String).flatMap(Double.init).map { $0 * 1e6 }),
                                       source: .catalog, asOf: Self.today())
            }
            return model
        }
    }

    static func today() -> String {
        let f = DateFormatter(); f.dateFormat = "yyyy-MM-dd"; f.locale = Locale(identifier: "en_US_POSIX"); return f.string(from: Date())
    }
}

// MARK: - LM Studio native model list

/// LM Studio's OpenAI-compatible `/v1/models` lists ids only. Its native REST API states capabilities:
/// v1 `GET /api/v1/models` → `{"models":[{"key","type","max_context_length","capabilities":{"vision","trained_for_tool_use"},
/// "loaded_instances":[{"id"}]}]}`; legacy v0 `GET /api/v0/models` → `{"data":[{"id","type":"vlm"|"llm"|"embeddings","max_context_length"}]}`.
/// Other OpenAI-compatible servers answer 404 here and are left untouched.
enum LMStudioNative {
    struct Info: Equatable { var vision: Bool?; var tools: Bool?; var context: Int?; var embedding: Bool }

    static func origin(_ provider: AIProvider) -> String? {
        guard let u = URL(string: provider.baseURL.trimmingCharacters(in: .whitespaces)), let scheme = u.scheme, let host = u.host else { return nil }
        return scheme + "://" + host + (u.port.map { ":\($0)" } ?? "")
    }

    static func requests(provider: AIProvider, apiKey: String?) -> [URLRequest] {
        guard let o = origin(provider) else { return [] }
        return ["/api/v1/models", "/api/v0/models"].compactMap { path in
            guard var r = try? baseRequest(url: URL(string: o + path), method: "GET", provider: provider, body: nil, timeout: 8) else { return nil }
            if let apiKey, !apiKey.isEmpty { r.setValue("Bearer \(apiKey)", forHTTPHeaderField: "Authorization") }
            return r
        }
    }

    /// Model id (as used by `/v1/models`) → what LM Studio states about it.
    static func parse(_ data: Data) -> [String: Info] {
        guard let o = jsonObject(data) else { return [:] }
        var out: [String: Info] = [:]
        if let list = o["models"] as? [[String: Any]] {          // v1
            for m in list {
                let caps = m["capabilities"] as? [String: Any]
                let type = m["type"] as? String
                let info = Info(vision: caps?["vision"] as? Bool ?? (type == "llm" ? false : nil),
                                tools: caps?["trained_for_tool_use"] as? Bool,
                                context: (m["max_context_length"] as? NSNumber).map { Int(truncating: $0) },
                                embedding: type == "embedding")
                var ids = Set<String>()
                if let key = m["key"] as? String { ids.insert(key) }
                for inst in (m["loaded_instances"] as? [[String: Any]]) ?? [] { if let id = inst["id"] as? String { ids.insert(id) } }
                for id in ids { out[id] = info }
            }
        } else if let list = o["data"] as? [[String: Any]] {      // v0
            for m in list {
                guard let id = m["id"] as? String else { continue }
                let type = m["type"] as? String
                out[id] = Info(vision: type == "vlm" ? true : (type == "llm" ? false : nil), tools: nil,
                               context: (m["max_context_length"] as? NSNumber).map { Int(truncating: $0) },
                               embedding: type == "embeddings")
            }
        }
        return out
    }

    static func apply(_ info: Info, to model: inout AIModel) {
        if let v = info.vision { model.modalities = v ? ["text", "image"] : ["text"]; model.modalitiesDeclared = true }
        if info.embedding { model.modalities = ["text"]; model.modalitiesDeclared = true }
        if model.supportsTools == nil, let t = info.tools { model.supportsTools = t }
        if model.contextWindow == nil, let c = info.context { model.contextWindow = c }
    }
}

// MARK: - Anthropic Messages

enum AnthropicWire: WireFormat {
    static let version = "2023-06-01"
    static func modelsRequest(provider: AIProvider, apiKey: String?) throws -> URLRequest {
        var r = try baseRequest(url: WireURL.join(provider.baseURL, "/v1/models?limit=100"), method: "GET", provider: provider, body: nil, timeout: 15)
        if let apiKey, !apiKey.isEmpty { r.setValue(apiKey, forHTTPHeaderField: "x-api-key") }
        r.setValue(version, forHTTPHeaderField: "anthropic-version")
        return r
    }

    /// The list endpoint names models; newer responses also carry token limits and a capabilities object.
    static func parseModels(_ data: Data, providerID: String) throws -> [AIModel] {
        guard let o = jsonObject(data), let list = o["data"] as? [[String: Any]] else { throw AIError.decoding("no data[] in /v1/models") }
        let stamp = nowMs()
        return list.compactMap { m in
            guard let id = m["id"] as? String else { return nil }
            var model = AIModel(providerID: providerID, modelID: id, displayName: m["display_name"] as? String, probedMs: stamp)
            model.contextWindow = int(m["max_input_tokens"])
            model.maxOutput = int(m["max_tokens"])
            if let caps = m["capabilities"] as? [String: Any] {
                func supported(_ key: String) -> Bool? { (caps[key] as? [String: Any])?["supported"] as? Bool }
                model.supportsJSONSchema = supported("structured_outputs")
                if let images = supported("image_input") {
                    model.modalities = images ? ["text", "image"] : ["text"]; model.modalitiesDeclared = true
                }
            }
            // Claude models take tool definitions across the Messages API; the list does not say so, so leave unknown.
            return model
        }
    }
}

// MARK: - Ollama native probe (/api/tags + /api/show)

enum OllamaProbe {
    static func tagsRequest(provider: AIProvider) throws -> URLRequest {
        try baseRequest(url: WireURL.join(provider.baseURL.replacingOccurrences(of: "/v1", with: ""), "/api/tags"),
                        method: "GET", provider: provider, body: nil, timeout: 15)
    }
    static func showRequest(provider: AIProvider, model: String) throws -> URLRequest {
        let body = try JSONSerialization.data(withJSONObject: ["model": model])
        return try baseRequest(url: WireURL.join(provider.baseURL.replacingOccurrences(of: "/v1", with: ""), "/api/show"),
                               method: "POST", provider: provider, body: body, timeout: 10)
    }
    static func parseTags(_ data: Data, providerID: String) throws -> [AIModel] {
        guard let o = jsonObject(data), let list = o["models"] as? [[String: Any]] else { throw AIError.decoding("no models[] in /api/tags") }
        let stamp = nowMs()
        return list.compactMap { m in
            guard let name = (m["model"] as? String) ?? (m["name"] as? String) else { return nil }
            return AIModel(providerID: providerID, modelID: name, probedMs: stamp)
        }
    }
    /// `capabilities` (completion, tools, vision, embedding) and `model_info["<arch>.context_length"]`.
    static func apply(show data: Data, to model: inout AIModel) {
        guard let o = jsonObject(data) else { return }
        if let caps = o["capabilities"] as? [String] {
            model.supportsTools = caps.contains("tools")
            model.modalities = caps.contains("vision") ? ["text", "image"] : ["text"]; model.modalitiesDeclared = true
            if caps.contains("embedding") && !caps.contains("completion") { model.modalities = ["text"] }
        }
        if let info = o["model_info"] as? [String: Any] {
            if let key = info.keys.first(where: { $0.hasSuffix(".context_length") }) { model.contextWindow = int(info[key]) }
        }
    }
}
