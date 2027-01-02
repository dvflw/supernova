export type Role = "owner" | "admin" | "member" | "viewer";
export type Framework = "nextjs" | "astro" | "static";

export type User = {
  id: number;
  name: string;
  email: string;
  is_admin: boolean;
};

export type TeamSummary = {
  id: number;
  name: string;
  slug: string;
  role: Role;
};

export type Team = {
  id: number;
  name: string;
  slug: string;
};

export type Project = {
  id: number;
  team_id: number;
  name: string;
  slug: string;
  description: string | null;
};

export type Plan = "small" | "medium" | "large";

export type Site = {
  id: number;
  project_id: number;
  name: string;
  slug: string;
  framework: Framework;
  plan: Plan;
  /** Another host serves it, and Supernova only watches it. */
  hosted_elsewhere: boolean;
  repository: string | null;
  production_branch: string;
  domain: string | null;
  zone_id: number | null;
  root_directory: string | null;
  build_command: string | null;
  output_directory: string | null;
  watch_paths: string | null;
  uptime_path: string | null;
  uptime_text: string | null;
  alert_requests: number | null;
  alert_error_percent: number | null;
  created_at: string;
};

/** A site with how it's doing (src/overview.rs). */
export type SiteOverview = {
  id: number;
  project_id: number;
  name: string;
  slug: string;
  framework: Framework;
  hosted_elsewhere: boolean;
  repository: string | null;
  domain: string | null;
  up: boolean | null;
  uptime: number | null;
  response_ms: number | null;
  open_alerts: number;
  deployment_id: number | null;
  deployment_status: DeploymentStatus | null;
  deployment_message: string | null;
  deployed_at: string | null;
};

export const frameworkLabels: Record<Framework, string> = {
  nextjs: "Next.js",
  astro: "Astro",
  static: "Static",
};

export const roleLabels: Record<Role, string> = {
  owner: "Owner",
  admin: "Admin",
  member: "Member",
  viewer: "Viewer",
};

export type PermissionCheck = {
  permission: string;
  used_for: string;
  ok: boolean;
  detail: string | null;
  /** Only needed by features that are off until someone turns them on. */
  optional?: boolean;
  /** Cloudflare gave no clear answer. */
  unsure?: boolean;
};

/** A permission Supernova asks for on a Cloudflare API token. */
export type TokenPermission = {
  permission: string;
  used_for: string;
  optional: boolean;
};

export type CloudProvider = "cloudflare" | "digital_ocean" | "this_server";

export type CloudAccount = {
  id: number;
  provider: CloudProvider;
  name: string;
  external_id: string;
  token_hint: string;
  checks: PermissionCheck[];
  checked_at: string | null;
};

export type Zone = {
  id: number;
  account_id: number;
  external_id: string;
  name: string;
  status: string;
  /** Set on the domain's own page. */
  provider?: CloudProvider;
};

export type DnsRecord = {
  id: string;
  type: string;
  name: string;
  content: string;
  ttl: number;
  proxied: boolean;
  proxiable: boolean;
  priority: number | null;
  comment: string | null;
};

export type DeploymentStatus =
  | "queued"
  | "building"
  | "deploying"
  | "ready"
  | "failed"
  | "cancelled";

export type Deployment = {
  id: number;
  site_id: number;
  status: DeploymentStatus;
  trigger: string;
  branch: string;
  commit_sha: string;
  commit_message: string | null;
  author: string | null;
  github_installation_id: number | null;
  error: string | null;
  worker_version_id: string | null;
  image: string | null;
  pull_request: number | null;
  preview_url: string | null;
  started_at: string | null;
  finished_at: string | null;
  created_at: string;
};

/** How a deployment is going (src/http/handlers/…/deployments.rs). */
export type DeploymentProgress = {
  status: DeploymentStatus;
  error: string | null;
  finished_at: string | null;
  /** `start` counts seconds from when the deployment was created; `seconds` is null while the step runs. `log_at` counts the log's characters before the step, when known. */
  steps: { label: string; start: number; seconds: number | null; log_at: number | null }[];
  /** Seconds from the deployment's creation until its end, or until now while it runs. */
  elapsed: number;
  /** The log written since the page last asked. */
  log: string;
  length: number;
};
