# Source releases

A source release consists of `dist/openphysicalai-<version>-source.tar.gz` and its `.sha256` file. The archive contains source, dependency locks, configuration examples, database DDL, tests, and documentation. Workspace data, credentials, local archives, Git history, installed dependencies, and build outputs stay outside the release.

1. Verify the release version in `package.json`, `package-lock.json`, `apps/api/Cargo.toml`, and `Cargo.lock`. Use the maintainer-approved project license and review the applicable third-party notices.
2. Install dependencies and run `npm run check` and `npm run test:simulation`. Select the Git commit to release, then run `npm run release:pack -- <commit>`. Use its full SHA for a repeatable build. The packager reads file content and modes from that commit and rejects tracked entries outside the release source policy.
3. Verify the archive's file list and contents against the same commit, check the checksum, and extract. This example selects the checked-out commit for version 0.1.0.

   ```bash
   commit="$(git rev-parse HEAD)"
   npm run release:pack -- "$commit"
   npm run release:pack -- "$commit" --verify dist/openphysicalai-0.1.0-source.tar.gz
   cd dist
   shasum -a 256 -c openphysicalai-0.1.0-source.tar.gz.sha256
   tar -xzf openphysicalai-0.1.0-source.tar.gz -C /path/to/clean-directory
   ```

4. Install and verify from the extracted directory.

   ```bash
   npm ci --ignore-scripts
   npm run check
   npm run build
   npm run release:smoke -- --release
   ```

   The smoke test uses an isolated SQLite database, temporary configuration, and loopback ports. It verifies the API version, first boot with nine tables, module and Agent initialization, catalog writes, optional-service diagnostics, and reads after restart. Verify real storage, rendering, and remote compute separately with authorized resources.
5. Review the archive contents and documentation. Publish the matching Git commit, verified archive, and checksum after maintainer approval.
