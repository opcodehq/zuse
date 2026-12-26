import Testing

@testable import ZuseCore

@Test func clonesOfOneRemoteAreOneProjectWhateverTheirHistory() {
  // A shallow clone can't read its root commit, so its id is the remote instead.
  let full = RepositorySpelling.project(id: "commit:abc", remote: "github.com/Acme/app")
  let shallow = RepositorySpelling.project(id: "github.com/acme/app", remote: "github.com/acme/app")
  #expect(full == "github.com/acme/app")
  #expect(shallow == full)
  #expect(RepositorySpelling.project(id: "commit:abc", remote: "github.com/other/app") != full)
  #expect(
    RepositorySpelling.project(id: "commit:abc:apps/web", remote: "github.com/acme/app")
      == "github.com/acme/app:apps/web")
  #expect(RepositorySpelling.project(id: "commit:abc", remote: nil) == "commit:abc")
  #expect(RepositorySpelling.project(id: nil, remote: nil) == nil)
}
