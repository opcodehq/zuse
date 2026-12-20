import Foundation

public struct ModelProvider: Identifiable, Equatable, Sendable {
  public struct Model: Decodable, Identifiable, Equatable, Sendable {
    public let id: String
    public let label: String
    public let available: Bool?
    public let defaultModel: Bool?
    public let optionDescriptors: [OptionDescriptor]?
    public var reasoning: OptionDescriptor? {
      optionDescriptors?.first {
        $0.kind == "select" && ($0.id == "reasoning" || $0.id == "effort")
      }
    }
    public init(
      id: String, label: String, available: Bool? = nil, defaultModel: Bool? = nil,
      optionDescriptors: [OptionDescriptor]? = nil
    ) {
      self.id = id
      self.label = label
      self.available = available
      self.defaultModel = defaultModel
      self.optionDescriptors = optionDescriptors
    }
    private enum CodingKeys: String, CodingKey {
      case id, label, available, defaultModel, optionDescriptors, reasoningLevels
    }
    /// The engine lists a model's levels as `reasoningLevels`; older servers describe them.
    public init(from decoder: Decoder) throws {
      let c = try decoder.container(keyedBy: CodingKeys.self)
      id = try c.decode(String.self, forKey: .id)
      label = try c.decode(String.self, forKey: .label)
      available = try c.decodeIfPresent(Bool.self, forKey: .available)
      defaultModel = try c.decodeIfPresent(Bool.self, forKey: .defaultModel)
      let described = try c.decodeIfPresent([OptionDescriptor].self, forKey: .optionDescriptors)
      let levels = try c.decodeIfPresent([String].self, forKey: .reasoningLevels) ?? []
      optionDescriptors = described ?? OptionDescriptor.reasoning(levels).map { [$0] }
    }
    public struct OptionDescriptor: Decodable, Equatable, Sendable {
      public let id: String
      public let kind: String
      public let defaultId: String?
      public let options: [Option]?
      public struct Option: Decodable, Identifiable, Equatable, Sendable {
        public let id: String
        public let label: String
      }
      /// A model's reasoning levels, or nil when there is nothing to choose.
      static func reasoning(_ levels: [String]) -> OptionDescriptor? {
        guard levels.count > 1 else { return nil }
        // The engine's `default_reasoning`: what runs when no level is picked.
        let standard = ["high", "medium"].first(where: levels.contains) ?? levels.first
        return OptionDescriptor(
          id: "reasoning", kind: "select", defaultId: standard,
          options: levels.map { Option(id: $0, label: CloudErrorText.reasoningLabel($0)) })
      }
    }
  }
  public let id: String
  public let name: String
  public let defaultModel: String
  public let models: [Model]
  public static func load(_ rpc: RPCClient) async throws -> [ModelProvider] {
    if await rpc.canonical { return try await parse(CanonicalWorkspace(rpc).catalog()) }
    return try parse(await rpc.call("model.catalog"))
  }
  public static func parse(_ value: JSONValue) throws -> [ModelProvider] {
    guard case .object(let entries) = value["providers"] else {
      throw ClientError("Invalid model catalog.")
    }
    var decodeError: Error?
    var providers: [ModelProvider] = []
    for (id, entry) in entries.sorted(by: { $0.key < $1.key }) {
      do {
        let models = try entry["models"].decode([Model].self).filter { $0.available != false }
        guard !models.isEmpty else { continue }
        let preferred =
          entry["defaultModelId"].string ?? models.first { $0.defaultModel == true }?.id
        providers.append(
          ModelProvider(
            id: id, name: entry["displayName"].string ?? id,
            defaultModel: models.first { $0.id == preferred }?.id ?? models[0].id, models: models))
      } catch {
        decodeError = decodeError ?? error
      }
    }
    if providers.isEmpty, let decodeError { throw decodeError }
    return providers
  }
}
