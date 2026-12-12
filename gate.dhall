{-
life/gate.dhall — this repository's commit gate. `gate.json` is generated from
it and committed; `the table matches its Dhall` re-renders and diffs it.
-}
let G = ../dev-lint/gate/schema.dhall

in  { name = "life"
    , checks =
          [ G.Check::{
            , name = "formatting"
            , argv = G.inDevShell [ "cargo", "fmt", "--all", "--check" ]
            , timeout_s = 180
            }
          , G.Check::{
            , {-  Clippy gets its own target directory: clippy-driver and rustc
                  fingerprint the workspace differently and evict each other in a
                  shared one, so a plain `cargo build` between commits would force
                  clippy to recompile everything. Costs one extra copy of the deps.
              -}
              name = "clippy"
            , argv =
                G.inDevShell
                  [ "cargo", "clippy", "--all-targets", "--", "-D", "warnings" ]
            , env = G.clippyTarget
            , timeout_s = 1800
            }
          , G.cargoDoc
          , G.Check::{
            , {-  The whole suite against a throwaway MariaDB: the queries are runtime
                  strings, so running them is the only check on them. Port 3320
                  because fleetwatch, messages and coach take 3317–3319 and the fleet
                  gate runs them together. One thread: the tests share one database.
              -}
              name = "tests (against a real MariaDB)"
            , argv =
                G.withTestDb
                  "../"
                  [ "--database"
                  , "life"
                  , "--user"
                  , "life"
                  , "--password"
                  , "life"
                  , "--url-env"
                  , "LIFE_TEST_DATABASE_URL"
                  , "--"
                  , "cargo"
                  , "test"
                  , "--"
                  , "--test-threads=1"
                  ]
            , timeout_s = 3600
            }
          , G.Check::{
            , name = "generated types are current"
            , argv = G.inDevShell [ "scripts/gen-types.sh", "--check" ]
            , timeout_s = 900
            }
          , G.Check::{
            , name = "frontend deps match the lockfile"
            , cwd = "frontend"
            , argv = G.inDevShell [ "pnpm", "install", "--frozen-lockfile" ]
            , env = G.nonInteractive
            , timeout_s = 900
            }
          , G.Check::{
            , name = "frontend lint"
            , cwd = "frontend"
            , argv = G.inDevShell [ "pnpm", "run", "lint" ]
            , env = G.nonInteractive
            , timeout_s = 900
            }
          , G.Check::{
            , name = "frontend formatting"
            , cwd = "frontend"
            , argv = G.inDevShell [ "pnpm", "run", "format:check" ]
            , env = G.nonInteractive
            , timeout_s = 900
            }
          , G.Check::{
            , {-  This app's own rules (frontend/ast-grep-rules). dev-lint reads only its
                  own rule directory, so without this row they run nowhere.
              -}
              name = "frontend app rules (ast-grep)"
            , cwd = "frontend"
            , argv = G.inDevShell [ "ast-grep", "scan" ]
            , timeout_s = 300
            }
          , G.Check::{
            , name = "frontend typecheck (e2e)"
            , cwd = "frontend"
            , argv = G.inDevShell [ "pnpm", "run", "typecheck:e2e" ]
            , env = G.nonInteractive
            , timeout_s = 900
            }
          , G.Check::{
            , name = "frontend build"
            , cwd = "frontend"
            , argv =
                G.ngBuild
                  "../../"
                  [ "dist/life-web/browser" ]
                  [ "pnpm", "exec", "ng", "build" ]
            , env = G.nonInteractive
            , timeout_s = 1800
            }
          , G.Check::{
            , name = "frontend unit tests"
            , cwd = "frontend"
            , argv = G.inDevShell [ "pnpm", "test" ]
            , report = Some G.Report.Ng
            , env = G.nonInteractive # G.oneAngularWorker
            , timeout_s = 1800
            }
          , G.Check::{
            , {-  Serves the dist the build row wrote. -}
              name = "frontend ui-check (phone-width layout harness)"
            , cwd = "frontend"
            , argv = G.inDevShell [ "pnpm", "run", "ui-check" ]
            , {-  Playwright deletes this at the start of every run, so the gate copies
                  it aside when this check fails.
              -}
              artifacts =
              [ "test-results" ]
            , env = G.nonInteractive
            , timeout_s = 1800
            }
          , G.Check::{
            , {-  The service worker, on the same build: it installs, caches the shell and
                  the read API, and a signed-in app opened offline stays signed in. Its
                  own Playwright project, because the layout suite blocks workers.
              -}
              name = "frontend offline-check (service worker)"
            , cwd = "frontend"
            , argv = G.inDevShell [ "pnpm", "run", "offline-check" ]
            , artifacts = [ "test-results" ]
            , env = G.nonInteractive
            , timeout_s = 600
            }
          , G.Check::{
            , {-  `--no-daemon`: a daemon started outside this shell, without
                  ANDROID_HOME, gets reused here and fails "SDK location not found".
              -}
              name = "android :app assembleDebug + unit tests"
            , cwd = "android"
            , argv =
              [ "nix"
              , "develop"
              , "git+file:../../recall?ref=HEAD#android"
              , "--no-warn-dirty"
              , "--command"
              , "./gradlew"
              , "--console=plain"
              , "--no-daemon"
              , ":app:assembleDebug"
              , ":app:testDebugUnitTest"
              ]
            , timeout_s = 1800
            }
          , G.Check::{
            , {-  `deploy/hm-agents.nix` runs the worker and the LLM host from these
                  flake outputs, which no other row builds. A repo that fails to build
                  stops home-manager activation for every local input, not just this one.
              -}
              name = "the Mac agents build (what home-manager deploys)"
            , argv =
              [ "nix"
              , "build"
              , "--no-warn-dirty"
              , "--no-link"
              , ".#emotion-worker"
              , ".#llm-host"
              ]
            , timeout_s = 1800
            }
          , G.Check::{
            , name = "the LLM host's tests"
            , argv =
              [ "nix"
              , "develop"
              , "--no-warn-dirty"
              , ".#llm-host"
              , "--command"
              , "pytest"
              , "-q"
              , "llm-host/tests"
              ]
            , timeout_s = 1800
            }
          , G.Check::{
            , name = "python: ruff"
            , argv =
              [ "nix"
              , "develop"
              , "--no-warn-dirty"
              , ".#llm-host"
              , "--command"
              , "bash"
              , "-c"
              , "ruff check llm-host tools && ruff format --check llm-host tools"
              ]
            , timeout_s = 600
            }
          , G.Check::{
            , name = "python: mypy"
            , argv =
              [ "nix"
              , "develop"
              , "--no-warn-dirty"
              , ".#llm-host"
              , "--command"
              , "mypy"
              , "--strict"
              , "llm-host/src"
              , "llm-host/tests"
              , "tools"
              ]
            , timeout_s = 600
            }
          , G.devLint "../"
          , G.checkTable "../dev-lint"
          ]
        # G.acting "../dev-lint"
    }
