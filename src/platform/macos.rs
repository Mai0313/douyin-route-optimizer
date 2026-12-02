use std::collections::HashSet;
use std::io::Write;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use crate::model::{ActiveConnection, PlatformInfo, parse_subnet_prefix};
use crate::platform::unsupported::{DryRunBlocker, NoopProcessHelper};
use crate::platform::{
    BlockerCapabilities, ConnectionMonitor, PlatformBackend, PlatformError, ProcessHelper,
    RouteBlocker,
};

const PS_BIN: &str = "/bin/ps";
const LSOF_BIN: &str = "/usr/sbin/lsof";
const PFCTL_BIN: &str = "/sbin/pfctl";
const PF_ANCHOR: &str = "com.apple/dro";
const PF_TABLE: &str = "dro_bad";
const TARGET_REMOTE_PORT: u16 = 443;
const NETWORK_SERVICE_TYPE_FLAG: &str = "--type=utility";
const NETWORK_SERVICE_SUBTYPE_FLAG: &str = "--utility-sub-type=network.mojom.NetworkService";
const ROOT_REQUIRED_MSG: &str =
    "macOS pf firewall control requires root privileges (run with sudo)";

/// Returns `true` when the current process is running with effective UID 0 (`root`).
pub fn is_root() -> bool {
    // SAFETY: `geteuid` is thread-safe, takes no arguments, and has no failure mode.
    unsafe { libc::geteuid() == 0 }
}

/// macOS TCP connection and process monitor backed by `/bin/ps` and `/usr/sbin/lsof`.
#[derive(Debug, Default)]
pub struct MacOsMonitor;

impl ConnectionMonitor for MacOsMonitor {
    fn find_target_pids(&self, target_process: &str) -> Result<Vec<u32>, PlatformError> {
        let output = run_ps(&["-axww", "-o", "pid=,comm="])?;
        Ok(parse_ps_pids(&output, target_process))
    }

    fn find_target_executable(
        &self,
        target_process: &str,
        override_path: Option<&Path>,
    ) -> Result<Option<PathBuf>, PlatformError> {
        if let Some(path) = override_path
            && path.exists()
        {
            return Ok(Some(path.to_path_buf()));
        }

        if let Ok(output) = run_ps(&["-axww", "-o", "pid=,comm="])
            && let Some(path) = find_ps_executable(&output, target_process)
            && path.exists()
        {
            return Ok(Some(path));
        }

        let home = std::env::var_os("HOME").map(PathBuf::from);
        for candidate in default_app_executable_candidates(target_process, home.as_deref()) {
            if candidate.exists() {
                return Ok(Some(candidate));
            }
        }

        Ok(None)
    }

    fn list_tcp_connections(&self, pids: &[u32]) -> Result<Vec<ActiveConnection>, PlatformError> {
        if pids.is_empty() {
            return Ok(Vec::new());
        }

        let pid_arg = pids
            .iter()
            .map(u32::to_string)
            .collect::<Vec<_>>()
            .join(",");

        let output = Command::new(LSOF_BIN)
            .args([
                "-nP",
                "-a",
                "-p",
                &pid_arg,
                "-iTCP:443",
                "-sTCP:ESTABLISHED,SYN_SENT",
                "-F",
                "pTn",
            ])
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .output()?;

        let stdout = String::from_utf8_lossy(&output.stdout);
        if stdout.trim().is_empty() {
            return Ok(Vec::new());
        }

        Ok(parse_lsof_tcp_connections(&stdout))
    }
}

/// macOS Packet Filter (`pf`) dynamic anchor route blocker.
#[derive(Debug, Default)]
pub struct MacOsBlocker {
    initialized: bool,
    pf_token: Option<String>,
}

impl RouteBlocker for MacOsBlocker {
    fn probe(&self) -> Result<BlockerCapabilities, PlatformError> {
        if !Path::new(PFCTL_BIN).exists() {
            return Err(PlatformError::Unsupported(format!(
                "{PFCTL_BIN} is not available"
            )));
        }
        if !is_root() {
            return Err(PlatformError::PermissionDenied(
                ROOT_REQUIRED_MSG.to_string(),
            ));
        }
        Ok(self.capabilities())
    }

    fn initialize(&mut self, _app_path: Option<&Path>) -> Result<(), PlatformError> {
        if !is_root() {
            return Err(PlatformError::PermissionDenied(
                ROOT_REQUIRED_MSG.to_string(),
            ));
        }
        if self.initialized {
            return Ok(());
        }

        let enable_output = run_pfctl(&["-E"], None)?;
        let token = parse_pf_token(&enable_output);

        let rules = render_anchor_rules();
        if let Err(err) = run_pfctl(&["-a", PF_ANCHOR, "-f", "-"], Some(&rules)) {
            if let Some(ref tok) = token {
                let _ = release_pf_token(tok);
            }
            return Err(err);
        }

        self.pf_token = token;
        self.initialized = true;
        Ok(())
    }

    fn block_ip(&mut self, ip: IpAddr) -> Result<(), PlatformError> {
        let entry = validate_ip(ip)?;
        if !self.initialized {
            return Err(PlatformError::OsError(
                "macOS pf blocker is not initialized".to_string(),
            ));
        }
        run_pfctl(
            &["-a", PF_ANCHOR, "-t", PF_TABLE, "-T", "add", &entry],
            None,
        )?;
        Ok(())
    }

    fn unblock_ip(&mut self, ip: IpAddr) -> Result<(), PlatformError> {
        let entry = validate_ip(ip)?;
        if !self.initialized {
            return Ok(());
        }
        run_pfctl(
            &["-a", PF_ANCHOR, "-t", PF_TABLE, "-T", "delete", &entry],
            None,
        )?;
        Ok(())
    }

    fn block_subnet(&mut self, subnet: &str) -> Result<(), PlatformError> {
        let entry = validate_subnet(subnet)?;
        if !self.initialized {
            return Err(PlatformError::OsError(
                "macOS pf blocker is not initialized".to_string(),
            ));
        }
        run_pfctl(
            &["-a", PF_ANCHOR, "-t", PF_TABLE, "-T", "add", &entry],
            None,
        )?;
        Ok(())
    }

    fn unblock_subnet(&mut self, subnet: &str) -> Result<(), PlatformError> {
        let entry = validate_subnet(subnet)?;
        if !self.initialized {
            return Ok(());
        }
        run_pfctl(
            &["-a", PF_ANCHOR, "-t", PF_TABLE, "-T", "delete", &entry],
            None,
        )?;
        Ok(())
    }

    fn clear_all(&mut self) -> Result<(), PlatformError> {
        if !self.initialized {
            return Ok(());
        }
        run_pfctl(&["-a", PF_ANCHOR, "-t", PF_TABLE, "-T", "flush"], None)?;
        Ok(())
    }

    fn shutdown(&mut self) -> Result<(), PlatformError> {
        if !self.initialized && self.pf_token.is_none() {
            return Ok(());
        }

        let flush_result = if self.initialized {
            run_pfctl(&["-a", PF_ANCHOR, "-F", "all"], None)
        } else {
            Ok(String::new())
        };

        let release_result = match self.pf_token.take() {
            Some(token) => release_pf_token(&token),
            None => Ok(()),
        };

        self.initialized = false;

        flush_result?;
        release_result?;
        Ok(())
    }

    fn capabilities(&self) -> BlockerCapabilities {
        BlockerCapabilities {
            backend_name: "macos-pf".to_string(),
            is_elevated: is_root(),
            per_app_blocking: false,
            supports_ipv6: true,
            supports_subnet_blocking: true,
        }
    }
}

impl Drop for MacOsBlocker {
    fn drop(&mut self) {
        let _ = self.shutdown();
    }
}

/// macOS process helper for restarting target network utility subprocesses.
#[derive(Debug, Default)]
pub struct MacOsProcessHelper;

impl ProcessHelper for MacOsProcessHelper {
    fn restart_network_service(
        &self,
        _target_process: &str,
        pids: &[u32],
    ) -> Result<usize, PlatformError> {
        if pids.is_empty() {
            return Ok(0);
        }

        let output = run_ps(&["-axww", "-o", "pid=,command="])?;
        let targets = find_network_service_pids(&output, pids);
        let mut terminated = 0usize;

        for pid in targets {
            let Ok(raw_pid) = libc::pid_t::try_from(pid) else {
                continue;
            };
            if raw_pid <= 0 {
                continue;
            }
            // SAFETY: `raw_pid` is strictly positive, so `kill` signals a single target process.
            let rc = unsafe { libc::kill(raw_pid, libc::SIGTERM) };
            if rc == 0 {
                terminated += 1;
            }
        }

        Ok(terminated)
    }
}

/// Creates the macOS [`PlatformBackend`].
pub fn create_backend(target_process: &str, dry_run: bool) -> PlatformBackend {
    let elevated = is_root();
    let blocker: Box<dyn RouteBlocker> = if dry_run {
        Box::new(DryRunBlocker::default())
    } else {
        Box::new(MacOsBlocker::default())
    };
    let process_helper: Box<dyn ProcessHelper> = if dry_run {
        Box::new(NoopProcessHelper)
    } else {
        Box::new(MacOsProcessHelper)
    };
    let caps = blocker.capabilities();
    PlatformBackend {
        monitor: Box::new(MacOsMonitor),
        blocker,
        process_helper,
        info: PlatformInfo {
            os: std::env::consts::OS.to_string(),
            backend_name: caps.backend_name,
            is_elevated: elevated,
            per_app_blocking: caps.per_app_blocking,
            supports_ipv6: caps.supports_ipv6,
            target_process: target_process.to_string(),
        },
    }
}

fn run_ps(args: &[&str]) -> Result<String, PlatformError> {
    let output = Command::new(PS_BIN)
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .output()?;

    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        return Err(PlatformError::CommandFailed(format!(
            "ps {} failed (status {}): {}",
            args.join(" "),
            output.status,
            stderr.trim()
        )));
    }

    Ok(String::from_utf8_lossy(&output.stdout).into_owned())
}

fn run_pfctl(args: &[&str], stdin_data: Option<&str>) -> Result<String, PlatformError> {
    let mut cmd = Command::new(PFCTL_BIN);
    cmd.args(args).stdout(Stdio::piped()).stderr(Stdio::piped());

    if stdin_data.is_some() {
        cmd.stdin(Stdio::piped());
    } else {
        cmd.stdin(Stdio::null());
    }

    let mut child = cmd.spawn()?;
    if let Some(input) = stdin_data
        && let Some(mut stdin) = child.stdin.take()
    {
        stdin.write_all(input.as_bytes())?;
    }

    let output = child.wait_with_output()?;
    let combined = combine_output(&output.stdout, &output.stderr);
    if !output.status.success() {
        return Err(PlatformError::CommandFailed(format!(
            "pfctl {} failed (status {}): {}",
            args.join(" "),
            output.status,
            combined.trim()
        )));
    }

    Ok(combined)
}

fn release_pf_token(token: &str) -> Result<(), PlatformError> {
    run_pfctl(&["-X", token], None)?;
    Ok(())
}

fn combine_output(stdout: &[u8], stderr: &[u8]) -> String {
    let out = String::from_utf8_lossy(stdout);
    let err = String::from_utf8_lossy(stderr);
    match (out.is_empty(), err.is_empty()) {
        (true, true) => String::new(),
        (false, true) => out.into_owned(),
        (true, false) => err.into_owned(),
        (false, false) => format!("{out}\n{err}"),
    }
}

fn render_anchor_rules() -> String {
    format!(
        "table <{PF_TABLE}> persist\n\
         block return-rst out quick inet proto tcp to <{PF_TABLE}> port 443\n\
         block return-rst out quick inet6 proto tcp to <{PF_TABLE}> port 443\n"
    )
}

fn parse_pf_token(output: &str) -> Option<String> {
    for line in output.lines() {
        let Some((label, value)) = line.split_once(':') else {
            continue;
        };
        if label.trim().eq_ignore_ascii_case("token") {
            let token = value.trim();
            if !token.is_empty() && token.chars().all(|c| c.is_ascii_digit()) {
                return Some(token.to_string());
            }
        }
    }
    None
}

fn validate_ip(ip: IpAddr) -> Result<String, PlatformError> {
    let ip = ip.to_canonical();
    if ip.is_unspecified() {
        return Err(PlatformError::InvalidInput(format!(
            "cannot target unspecified IP address: {ip}"
        )));
    }
    Ok(ip.to_string())
}

fn validate_subnet(subnet: &str) -> Result<String, PlatformError> {
    let Some((addr, prefix_len)) = parse_subnet_prefix(subnet) else {
        return Err(PlatformError::InvalidInput(format!(
            "invalid CIDR subnet: {subnet}"
        )));
    };
    if addr.is_unspecified() && prefix_len == 0 {
        return Err(PlatformError::InvalidInput(format!(
            "cannot target default route subnet: {subnet}"
        )));
    }
    Ok(format!("{addr}/{prefix_len}"))
}

fn extract_basename(raw: &str) -> &str {
    let trimmed = raw.trim().trim_end_matches(['/', '\\']);
    trimmed.rsplit(['/', '\\']).next().unwrap_or(trimmed)
}

fn normalize_process_name(raw: &str) -> String {
    let base = extract_basename(raw).to_ascii_lowercase();
    base.strip_suffix(".app")
        .or_else(|| base.strip_suffix(".exe"))
        .unwrap_or(&base)
        .to_string()
}

fn process_name_matches(comm: &str, normalized_target: &str) -> bool {
    if normalized_target.is_empty() {
        return false;
    }
    let comm_name = normalize_process_name(comm);
    if comm_name == normalized_target {
        return true;
    }
    let helper_prefix = format!("{normalized_target} helper");
    comm_name.starts_with(&helper_prefix)
}

fn parse_ps_entries(output: &str) -> Vec<(u32, String)> {
    let mut entries = Vec::new();
    for line in output.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let Some(split_idx) = trimmed.find(char::is_whitespace) else {
            continue;
        };
        let Ok(pid) = trimmed[..split_idx].parse::<u32>() else {
            continue;
        };
        let command = trimmed[split_idx..].trim_start();
        if command.is_empty() {
            continue;
        }
        entries.push((pid, command.to_string()));
    }
    entries
}

fn parse_ps_pids(output: &str, target_process: &str) -> Vec<u32> {
    let target = normalize_process_name(target_process);
    if target.is_empty() {
        return Vec::new();
    }
    let mut pids: Vec<u32> = parse_ps_entries(output)
        .into_iter()
        .filter(|(_, comm)| process_name_matches(comm, &target))
        .map(|(pid, _)| pid)
        .collect();
    pids.sort_unstable();
    pids.dedup();
    pids
}

fn find_ps_executable(output: &str, target_process: &str) -> Option<PathBuf> {
    let target = normalize_process_name(target_process);
    if target.is_empty() {
        return None;
    }

    let mut helper_fallback: Option<PathBuf> = None;
    for (_, comm) in parse_ps_entries(output) {
        if !comm.starts_with('/') {
            continue;
        }
        let comm_name = normalize_process_name(&comm);
        if comm_name == target {
            return Some(PathBuf::from(comm));
        }
        if helper_fallback.is_none() && process_name_matches(&comm, &target) {
            helper_fallback = Some(PathBuf::from(comm));
        }
    }

    helper_fallback
}

fn default_app_executable_candidates(
    target_process: &str,
    home_dir: Option<&Path>,
) -> Vec<PathBuf> {
    let normalized = normalize_process_name(target_process);
    let app_name = if normalized.is_empty() || normalized == "douyin" {
        "Douyin".to_string()
    } else {
        let raw_base = extract_basename(target_process);
        raw_base
            .strip_suffix(".app")
            .or_else(|| raw_base.strip_suffix(".APP"))
            .unwrap_or(raw_base)
            .to_string()
    };

    let relative = format!("Applications/{app_name}.app/Contents/MacOS/{app_name}");
    let mut candidates = vec![PathBuf::from("/").join(&relative)];
    if let Some(home) = home_dir {
        candidates.push(home.join(&relative));
    }
    candidates
}

fn find_network_service_pids(ps_output: &str, allowed_pids: &[u32]) -> Vec<u32> {
    let allowed: HashSet<u32> = allowed_pids.iter().copied().collect();
    let mut matched: Vec<u32> = parse_ps_entries(ps_output)
        .into_iter()
        .filter(|(pid, command)| {
            allowed.contains(pid)
                && command.contains(NETWORK_SERVICE_TYPE_FLAG)
                && command.contains(NETWORK_SERVICE_SUBTYPE_FLAG)
        })
        .map(|(pid, _)| pid)
        .collect();
    matched.sort_unstable();
    matched.dedup();
    matched
}

fn parse_lsof_local_port(local: &str) -> Option<u16> {
    let local = local.trim();
    if let Some(rest) = local.strip_prefix('[') {
        let (_, port_part) = rest.split_once("]:")?;
        return port_part.parse().ok();
    }
    let (_, port_part) = local.rsplit_once(':')?;
    port_part.parse().ok()
}

fn parse_lsof_endpoint(endpoint: &str) -> Option<(IpAddr, u16)> {
    let endpoint = endpoint.trim();
    if let Some(rest) = endpoint.strip_prefix('[') {
        let (addr_part, port_part) = rest.split_once("]:")?;
        let addr_clean = addr_part.split('%').next()?;
        let ip = addr_clean.parse::<Ipv6Addr>().ok()?;
        let port = port_part.parse::<u16>().ok()?;
        return Some((IpAddr::V6(ip), port));
    }
    let (addr_part, port_part) = endpoint.rsplit_once(':')?;
    let ip = addr_part.parse::<Ipv4Addr>().ok()?;
    let port = port_part.parse::<u16>().ok()?;
    Some((IpAddr::V4(ip), port))
}

fn flush_lsof_record(
    current_pid: Option<u32>,
    pending_name: &mut Option<&str>,
    pending_state: &mut Option<&str>,
    connections: &mut Vec<ActiveConnection>,
) {
    let name = pending_name.take();
    let state = pending_state.take();

    let (Some(pid), Some(name)) = (current_pid, name) else {
        return;
    };

    if let Some(tcp_state) = state
        && tcp_state != "ESTABLISHED"
        && tcp_state != "SYN_SENT"
    {
        return;
    }

    let Some((local_part, remote_part)) = name.split_once("->") else {
        return;
    };
    let Some(local_port) = parse_lsof_local_port(local_part) else {
        return;
    };
    let Some((remote_ip, remote_port)) = parse_lsof_endpoint(remote_part) else {
        return;
    };
    if remote_port != TARGET_REMOTE_PORT {
        return;
    }

    let remote_ip = remote_ip.to_canonical();
    connections.push(ActiveConnection {
        pid,
        local_port,
        remote_ip,
        remote_port,
        is_ipv6: matches!(remote_ip, IpAddr::V6(_)),
    });
}

fn parse_lsof_tcp_connections(output: &str) -> Vec<ActiveConnection> {
    let mut connections = Vec::new();
    let mut current_pid: Option<u32> = None;
    let mut pending_name: Option<&str> = None;
    let mut pending_state: Option<&str> = None;

    for raw_line in output.lines() {
        let line = raw_line.trim_end_matches('\r');
        if line.is_empty() {
            continue;
        }

        let mut chars = line.chars();
        let Some(tag) = chars.next() else {
            continue;
        };
        let rest = chars.as_str();

        match tag {
            'p' => {
                flush_lsof_record(
                    current_pid,
                    &mut pending_name,
                    &mut pending_state,
                    &mut connections,
                );
                current_pid = rest.trim().parse::<u32>().ok();
            }
            'f' => {
                flush_lsof_record(
                    current_pid,
                    &mut pending_name,
                    &mut pending_state,
                    &mut connections,
                );
            }
            'n' => {
                if pending_name.is_some() {
                    flush_lsof_record(
                        current_pid,
                        &mut pending_name,
                        &mut pending_state,
                        &mut connections,
                    );
                }
                pending_name = Some(rest.trim());
            }
            'T' => {
                if let Some(state) = rest.strip_prefix("ST=") {
                    if pending_state.is_some() {
                        flush_lsof_record(
                            current_pid,
                            &mut pending_name,
                            &mut pending_state,
                            &mut connections,
                        );
                    }
                    pending_state = Some(state.trim());
                }
            }
            _ => {}
        }
    }

    flush_lsof_record(
        current_pid,
        &mut pending_name,
        &mut pending_state,
        &mut connections,
    );

    connections
}

#[cfg(test)]
mod tests {
    use super::*;

    mod pf_token {
        use super::*;

        #[test]
        fn parses_standard_pfctl_enable_output() {
            let output = "\
No ALTQ support in kernel
ALTQ related functions disabled
pf enabled
Token : 14957632257996401531
";
            assert_eq!(
                parse_pf_token(output),
                Some("14957632257996401531".to_string())
            );
        }

        #[test]
        fn parses_compact_and_case_insensitive_token_line() {
            assert_eq!(
                parse_pf_token("token: 987654321"),
                Some("987654321".to_string())
            );
        }

        #[test]
        fn rejects_missing_or_non_numeric_tokens() {
            assert_eq!(parse_pf_token("pf enabled\n"), None);
            assert_eq!(parse_pf_token("Token : \n"), None);
            assert_eq!(parse_pf_token("Token : abc123\n"), None);
        }
    }

    mod anchor_rules {
        use super::*;

        #[test]
        fn formats_expected_pf_anchor_rules() {
            assert_eq!(
                render_anchor_rules(),
                "table <dro_bad> persist\n\
                 block return-rst out quick inet proto tcp to <dro_bad> port 443\n\
                 block return-rst out quick inet6 proto tcp to <dro_bad> port 443\n"
            );
        }
    }

    mod validation {
        use super::*;

        #[test]
        fn validates_ips_and_rejects_unspecified() {
            assert_eq!(
                validate_ip("110.242.68.66".parse().unwrap()).unwrap(),
                "110.242.68.66"
            );
            assert_eq!(
                validate_ip("::ffff:110.242.68.66".parse().unwrap()).unwrap(),
                "110.242.68.66"
            );
            assert_eq!(
                validate_ip("2408:8000:1234::1".parse().unwrap()).unwrap(),
                "2408:8000:1234::1"
            );
            assert!(matches!(
                validate_ip("0.0.0.0".parse().unwrap()),
                Err(PlatformError::InvalidInput(_))
            ));
            assert!(matches!(
                validate_ip("::".parse().unwrap()),
                Err(PlatformError::InvalidInput(_))
            ));
            assert!(matches!(
                validate_ip("::ffff:0.0.0.0".parse().unwrap()),
                Err(PlatformError::InvalidInput(_))
            ));
        }

        #[test]
        fn validates_subnets_and_rejects_invalid_or_default_route() {
            assert_eq!(
                validate_subnet("110.242.68.0/24").unwrap(),
                "110.242.68.0/24"
            );
            assert_eq!(
                validate_subnet("2408:8000:1234::/48").unwrap(),
                "2408:8000:1234::/48"
            );
            assert!(matches!(
                validate_subnet("not-a-cidr"),
                Err(PlatformError::InvalidInput(_))
            ));
            assert!(matches!(
                validate_subnet("1.2.3.4/33"),
                Err(PlatformError::InvalidInput(_))
            ));
            assert!(matches!(
                validate_subnet("0.0.0.0/0"),
                Err(PlatformError::InvalidInput(_))
            ));
            assert!(matches!(
                validate_subnet("::/0"),
                Err(PlatformError::InvalidInput(_))
            ));
        }

        #[test]
        fn blocker_rejects_invalid_subnet_before_running_pfctl() {
            let mut blocker = MacOsBlocker::default();
            assert!(matches!(
                blocker.block_subnet("bad-subnet"),
                Err(PlatformError::InvalidInput(_))
            ));
            assert!(matches!(
                blocker.unblock_subnet("bad-subnet"),
                Err(PlatformError::InvalidInput(_))
            ));
        }

        #[test]
        fn blocker_shutdown_is_idempotent_when_uninitialized() {
            let mut blocker = MacOsBlocker::default();
            assert!(blocker.shutdown().is_ok());
            assert!(blocker.shutdown().is_ok());
        }
    }

    mod ps_parsing {
        use super::*;

        const SAMPLE_PS: &str = "\
  101 /Applications/Douyin.app/Contents/MacOS/Douyin
  102 /Applications/Douyin.app/Contents/Frameworks/Douyin Helper.app/Contents/MacOS/Douyin Helper
  103 /Applications/Douyin.app/Contents/Frameworks/Douyin Helper (Network).app/Contents/MacOS/Douyin Helper (Network)
  104 /Applications/Douyin.app/Contents/Frameworks/Douyin Helper (Renderer).app/Contents/MacOS/Douyin Helper (Renderer)
  205 /Applications/DouyinLite.app/Contents/MacOS/DouyinLite
  306 /usr/sbin/mDNSResponder
";

        #[test]
        fn matches_douyin_and_chromium_helpers_case_insensitively() {
            assert_eq!(parse_ps_pids(SAMPLE_PS, "Douyin"), vec![101, 102, 103, 104]);
            assert_eq!(
                parse_ps_pids(SAMPLE_PS, "douyin.app"),
                vec![101, 102, 103, 104]
            );
            assert_eq!(
                parse_ps_pids(SAMPLE_PS, "/Applications/Douyin.app/Contents/MacOS/Douyin"),
                vec![101, 102, 103, 104]
            );
        }

        #[test]
        fn ignores_empty_target_and_unrelated_processes() {
            assert!(parse_ps_pids(SAMPLE_PS, "").is_empty());
            assert!(parse_ps_pids(SAMPLE_PS, "Firefox").is_empty());
        }

        #[test]
        fn prefers_main_executable_over_helper() {
            let ps_helper_first = "\
  103 /Applications/Douyin.app/Contents/Frameworks/Douyin Helper (Network).app/Contents/MacOS/Douyin Helper (Network)
  101 /Applications/Douyin.app/Contents/MacOS/Douyin
";
            assert_eq!(
                find_ps_executable(ps_helper_first, "douyin"),
                Some(PathBuf::from(
                    "/Applications/Douyin.app/Contents/MacOS/Douyin"
                ))
            );
        }

        #[test]
        fn builds_default_app_bundle_candidates() {
            let home = Path::new("/Users/tester");
            assert_eq!(
                default_app_executable_candidates("douyin", Some(home)),
                vec![
                    PathBuf::from("/Applications/Douyin.app/Contents/MacOS/Douyin"),
                    PathBuf::from("/Users/tester/Applications/Douyin.app/Contents/MacOS/Douyin"),
                ]
            );
        }

        #[test]
        fn finds_only_network_service_utility_pids_within_allowed_set() {
            let ps_command = "\
  101 /Applications/Douyin.app/Contents/MacOS/Douyin
  103 /Applications/Douyin.app/Contents/Frameworks/Douyin Helper.app/Contents/MacOS/Douyin Helper --type=utility --utility-sub-type=network.mojom.NetworkService --lang=zh-CN
  104 /Applications/Douyin.app/Contents/Frameworks/Douyin Helper.app/Contents/MacOS/Douyin Helper --type=renderer
  999 /Applications/Chrome.app/Contents/Frameworks/Chrome Helper.app/Contents/MacOS/Chrome Helper --type=utility --utility-sub-type=network.mojom.NetworkService
";
            assert_eq!(
                find_network_service_pids(ps_command, &[101, 103, 104]),
                vec![103]
            );
        }

        #[test]
        fn matches_long_command_line_network_service_beyond_100_columns() {
            let long_line = "  512 /Applications/Douyin.app/Contents/Frameworks/Douyin Framework.framework/Versions/120.0.0.0/Helpers/Douyin Helper (Network).app/Contents/MacOS/Douyin Helper (Network) --lang=zh-CN --user-data-dir=/Users/tester/Library/Application Support/Douyin --type=utility --utility-sub-type=network.mojom.NetworkService --shared-files\n";
            assert!(long_line.len() > 100);
            assert_eq!(find_network_service_pids(long_line, &[512]), vec![512]);
        }
    }

    mod lsof_parsing {
        use super::*;

        #[test]
        fn parses_ipv4_and_ipv6_established_and_syn_sent_connections() {
            let sample = "\
p103
f42
n192.168.1.10:51234->110.242.68.66:443
TST=ESTABLISHED
TQR=0
TQS=0
f43
n[2001:db8::10]:51235->[2408:8000:1234::1]:443
TST=SYN_SENT
f44
n[fe80::1%en0]:51236->[2408:8000:1234::2]:443
TST=ESTABLISHED
p104
f19
n192.168.1.10:52000->110.242.68.67:443
TST=ESTABLISHED
";
            let conns = parse_lsof_tcp_connections(sample);
            assert_eq!(
                conns,
                vec![
                    ActiveConnection {
                        pid: 103,
                        local_port: 51234,
                        remote_ip: "110.242.68.66".parse().unwrap(),
                        remote_port: 443,
                        is_ipv6: false,
                    },
                    ActiveConnection {
                        pid: 103,
                        local_port: 51235,
                        remote_ip: "2408:8000:1234::1".parse().unwrap(),
                        remote_port: 443,
                        is_ipv6: true,
                    },
                    ActiveConnection {
                        pid: 103,
                        local_port: 51236,
                        remote_ip: "2408:8000:1234::2".parse().unwrap(),
                        remote_port: 443,
                        is_ipv6: true,
                    },
                    ActiveConnection {
                        pid: 104,
                        local_port: 52000,
                        remote_ip: "110.242.68.67".parse().unwrap(),
                        remote_port: 443,
                        is_ipv6: false,
                    },
                ]
            );
        }

        #[test]
        fn ignores_listen_non_443_and_closed_states() {
            let sample = "\
p103
f10
n*:443
TST=LISTEN
f11
n127.0.0.1:443
TST=LISTEN
f12
n192.168.1.10:51240->110.242.68.66:80
TST=ESTABLISHED
f13
n192.168.1.10:443->110.242.68.66:54321
TST=ESTABLISHED
f14
n192.168.1.10:51241->110.242.68.66:443
TST=CLOSE_WAIT
f15
n192.168.1.10:51242->110.242.68.66:443
TST=TIME_WAIT
f16
n192.168.1.10:51243->110.242.68.68:443
TST=ESTABLISHED
";
            let conns = parse_lsof_tcp_connections(sample);
            assert_eq!(
                conns,
                vec![ActiveConnection {
                    pid: 103,
                    local_port: 51243,
                    remote_ip: "110.242.68.68".parse().unwrap(),
                    remote_port: 443,
                    is_ipv6: false,
                }]
            );
        }

        #[test]
        fn handles_state_before_name_and_missing_fd_lines() {
            let sample = "\
p500
TST=ESTABLISHED
n10.0.0.5:40001->1.1.1.1:443
TST=SYN_SENT
n[2606:4700::1]:40002->[2606:4700:4700::1111]:443
";
            let conns = parse_lsof_tcp_connections(sample);
            assert_eq!(conns.len(), 2);
            assert_eq!(conns[0].pid, 500);
            assert_eq!(conns[0].remote_ip, "1.1.1.1".parse::<IpAddr>().unwrap());
            assert!(!conns[0].is_ipv6);
            assert_eq!(conns[1].pid, 500);
            assert_eq!(
                conns[1].remote_ip,
                "2606:4700:4700::1111".parse::<IpAddr>().unwrap()
            );
            assert!(conns[1].is_ipv6);
        }

        #[test]
        fn canonicalizes_ipv4_mapped_ipv6_connections() {
            let sample = "\
p103
f45
n[::ffff:192.168.1.10]:51237->[::ffff:110.242.68.69]:443
TST=ESTABLISHED
";
            let conns = parse_lsof_tcp_connections(sample);
            assert_eq!(
                conns,
                vec![ActiveConnection {
                    pid: 103,
                    local_port: 51237,
                    remote_ip: "110.242.68.69".parse().unwrap(),
                    remote_port: 443,
                    is_ipv6: false,
                }]
            );
        }

        #[test]
        fn returns_empty_for_blank_or_unparseable_output() {
            assert!(parse_lsof_tcp_connections("").is_empty());
            assert!(parse_lsof_tcp_connections("p103\nf1\nnbad-endpoint->also-bad\n").is_empty());
        }
    }
}
