# Cutover from WordPress

The runbook for switching a domain from a WordPress site to wordrust once the
migration wizard (`/admin/migrate`, E14-13) has imported it. Design:
[migration/site.md §11](../migration/site.md#11-cutover-plan). Built in E14-14.

The short version: import, keep the old site running at `legacy.<domain>`,
send what isn't moved yet back to it through the strangler, switch DNS, and
switch back by DNS if needed.

## 1. Before the day

1. **Dry run and report.** In the wizard, run the dry run and read the Report
   step: what wasn't converted, and every old URL against staging. Missing
   URLs should be 0, or explained.
2. **Import into the live site** (Cutover step, needs your password again). It
   runs as a background job; a restart resumes it. When it finishes, the
   wizard checks every old URL against the live site.
3. **Decide what stays on WordPress** for now: forums, member areas, a shop,
   anything the report says isn't converted. These are the strangler's paths
   (§3), and the mapping plan's "paths that stay on the old site" so content
   keeps linking them there.
4. **Lower the DNS TTL** of the domain to 300 s or less, a day ahead.
5. **Give the old site its second name.** Add `legacy.<domain>` in DNS,
   pointing at the old server, and make WordPress answer on it (its
   `siteurl`/`home`, or `WP_HOME`/`WP_SITEURL` in `wp-config.php`). Check
   `https://legacy.<domain>/` works before going on.

## 2. On the day

1. **Freeze content** on WordPress if you can (optional): no new posts.
2. **Delta import.** Export again from WordPress (Tools → Export → All
   content) and upload it in the wizard's Cutover step ("Bring over what
   changed"), or run `cms import wxr newer.xml --remove-missing`. It imports
   with the same plan:
   - posts and pages changed in WordPress are updated, unless someone edited
     them here since the import (those are kept and listed);
   - new ones are created;
   - ones deleted in WordPress go to the trash here (restorable), unless
     edited here (kept and listed);
   - unchanged ones are left alone, so it's quick.
   The live URL check runs again afterwards.
3. **Turn on the strangler** if anything stays on WordPress (§3).
4. **Switch DNS** for the domain (and `www`) to the wordrust server. Caddy
   (or `cms` itself) gets the certificate on the first request.
5. **Compare old and new** once DNS has moved:

   ```sh
   cms import parity --old https://legacy.example.com --old-host example.com \
     --new https://example.com --site-title "Example" --out parity.json
   ```

   It crawls the old site and requests every URL from the new one: status
   after redirects, title, description, H1, canonical, and broken links on
   the new site. It exits 1 on a missing URL or a broken link. Pass
   `--expect /path` for pages that are private here on purpose (a
   password-protected post imported as a draft).
6. **Send password resets** if accounts came without usable passwords (the
   import report lists them).

## 3. The strangler

[`deploy/caddy/strangler.Caddyfile`](../../deploy/caddy/strangler.Caddyfile)
sends the paths not moved yet to the old site and everything else to
wordrust. WordPress's `/wp-admin` and `/wp-login.php` redirect to
`legacy.<domain>` (people sign in to WordPress there, never through the public
domain). Configure it with environment variables:

| Variable | Example |
|---|---|
| `SITE_ADDRESS` | `example.com, www.example.com` |
| `LEGACY_PATHS` | `/forums/* /members/*` |
| `LEGACY_UPSTREAM` | `https://legacy.example.com` |
| `LEGACY_HOST` | `legacy.example.com` |
| `LEGACY_URL` | `https://legacy.example.com` |
| `CMS_UPSTREAM` | `cms:8080` (the default) |

Import it from the proxy's Caddyfile (`import /etc/caddy/strangler.Caddyfile`)
in the optional `proxy` service ([docker.md](docker.md)). Shrink
`LEGACY_PATHS` as parts move over; when it's empty, drop the strangler and,
after the rollback period, the old site.

`scripts/strangler-test.sh` runs the file in Caddy 2.11.7 (Docker) against two
stand-ins and checks each rule; CI runs it (`strangler` job, [ci.md](ci.md)).

## 4. Switching back

- **Cut-back is a DNS revert:** point the domain at the old server again.
  `legacy.<domain>` was only given a second name, so WordPress still works.
- Anything written on wordrust after the switch (posts, comments, accounts)
  is **not** copied back. Export it first (`cms export`, or the content API)
  and re-enter what matters in WordPress.
- A bad import inside wordrust is undone from backups: take one before the
  import (`cms backup create`), restore with `cms backup restore`
  ([backups.md](backups.md)).

## 5. Afterwards

- Keep `legacy.<domain>` for at least 30 days [I], and until the strangler's
  path list is empty.
- The redirects the import made (old permalinks, `?p=` links, attachment pages,
  renamed terms) stay; leave them.
