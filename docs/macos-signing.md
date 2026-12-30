# Releases and macOS signing

Pushing a tag `v<version>` that matches `Cargo.toml` starts `.github/workflows/release.yml`. It runs
the tests and the public-data lint, builds five archives, signs and notarizes the two for macOS,
attests where all of them came from, and publishes them. A version with a hyphen, such as
`0.1.0-rc.1`, becomes a pre-release; since 0.2.0 versions have none.

**Signing.** macOS programs are signed with the maintainer's Developer ID, under the identifier
`com.aberoham.spo` and with the hardened runtime, and are notarized by Apple. Keep the identifier: a
different one makes macOS treat the program as new, and the keychain asks again. The signing job
fails if a credential is missing, if the signature is not the expected one, or if Apple does not
accept the program.

**Keychain questions after an upgrade.** A keychain item trusts the program that first made it, and `spo`
changes its items in place. rc.5 asked again after an upgrade from rc.4 where a build without this
signature had made the item (Observed). `spo auth logout` and a new sign-in with the released program make
the item new. Upgrades from rc.5 to rc.6 and from rc.6 to rc.7 then did not ask
(Observed, on one Mac with two accounts). A build of
your own can ask again each time it changes.

**Who can sign.** The credentials are in the GitHub environment `release`. It accepts only `v*` tags
and waits for the maintainer's approval, which administrators cannot skip. Only an administrator can
create such a tag. The job that builds never sees the credentials, and the job that signs
compiles nothing. It starts the finished program once, after the credentials are gone.

**Where it runs.** The macOS jobs run on the maintainer's own Apple silicon runner, in a clean virtual
machine for each job, when the variable `MAC_RUNNER` names it, and otherwise on GitHub's machines.
Pull requests from forks always run on GitHub's. The Intel program is tested through Rosetta.

**If a step fails,** run the failed jobs again; the unsigned archives are kept for that. If only the
last step failed, look at the release page first, and delete a release that is not whole. The tag
stays. `errSecInternalComponent` from `codesign` is retried three times by the script. If it still fails,
look at the machine before you run the job again.

**Homebrew.** The tap [aberoham/homebrew-tap](https://github.com/aberoham/homebrew-tap) looks for
stable releases on weekdays. A pre-release is published there only by name. The tap installs each
candidate on macOS and Linux, and checks its provenance, signature and notarization first.

**Checking a download.**

```bash
gh attestation verify spo-<tag>-<target>.tar.gz --repo aberoham/ms-spo-cli
codesign --verify --strict --check-notarization spo      # macOS
```

Do not run `contrib/resign.sh` on a released program. It would replace the signature, and the script
refuses to.
