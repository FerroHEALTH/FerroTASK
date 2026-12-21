// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

/** How a read of the gateway failed (`gateway::Failure`). */
export type Failure = {
    kind: 'forbidden' | 'refused' | 'unreachable' | 'unreadable' | 'noAdmin';
    status: number | null;
    code: string | null;
};

/** One part of a page, read on its own (`views::overview::Part`). */
export type Part<T> = { state: 'read'; value: T } | { state: 'failed'; failure: Failure };

/** A state the gateway observed (`federation::Health`). */
export type Health = 'reachable' | 'notProbed' | 'degraded' | 'unreachable' | 'excluded';

/** One member endpoint (`federation::Endpoint`). */
export type Endpoint = { id: string; health: Health; latencyMsP50: number | null; latencyMsP95: number | null };

/** One node (`federation::Node`). */
export type FederationNode = { id: string; systemId: string | null; health: Health; endpoints: Endpoint[] };

/** One organisation (`federation::Organisation`). */
export type Organisation = { id: string; health: Health; nodes: FederationNode[] };

/** One service the gateway asks (`federation::Service`). */
export type Service = { key: string; health: Health; fault: string | null };

/** The federation (`federation::Federation`). */
export type Federation = { organisations: Organisation[]; services: Service[]; replica: string | null };

/** How the gateway is deployed (`views::overview::Deployment`). */
export type Deployment = { production: boolean; version: string; replica: string };

/** How a query ended (`ferrotask_operator_api::query::QueryResult`). */
export type QueryResult = 'complete' | 'partial' | 'refused' | 'timed-out' | 'failed';

/** Every result, in the order a summary counts them. */
export const queryResults: readonly QueryResult[] = ['complete', 'partial', 'refused', 'timed-out', 'failed'];

/** One query as the log lists it (`views::queries::QueryRow`). */
export type QueryRow = {
    id: string;
    at: string;
    stored: { name: string; version: string } | null;
    aql: string | null;
    client: string | null;
    purposes: string[];
    result: QueryResult;
    answered: number;
    inScope: number;
    durationMs: number;
    rows: number;
};

/** The figures of the record's last day (`views::queries::Summary`). */
export type QuerySummary = {
    queries: number;
    results: Record<QueryResult, number>;
    medianMs: number | null;
    p95Ms: number | null;
    hourly: { hour: string; queries: number }[];
};

/** One member's part in a query (`views::queries::NodePart`). */
export type NodePart = {
    endpoint: string;
    node: string | null;
    organisation: string | null;
    status: string;
    latencyMs: number | null;
    rows: number | null;
};

/** The Overview's query figures (`views::queries::Figures`). */
export type QueryFigures = { summary: QuerySummary; recent: QueryRow[] };

/** Who holds a stored query (`ferrotask_operator_api::console::Owner`). */
export type StoredOwner = 'store' | 'file' | 'gateway';

/** One stored query as the registry lists it (`views::stored::RegistryRow`). */
export type RegistryRow = {
    name: string;
    namespace: string;
    newest: string;
    versions: number;
    owner: StoredOwner;
    saved: string;
};

/** One version of a stored query (`views::stored::Held`). */
export type StoredVersionView = { version: string; saved: string; aql: string };

/** One stored query with every version, newest first (`views::stored::Detail`). */
export type StoredDetail = { name: string; owner: StoredOwner; versions: StoredVersionView[] };

/** One member's copy of a version (`views::stored::Copy`). */
export type StoredCopy = {
    endpoint: string;
    node: string | null;
    organisation: string | null;
    status: string;
    code: string | null;
    latencyMs: number | null;
};

/** Each member's copy of one version (`views::stored::Copies`). */
export type StoredCopies = { status: number; registry: string | null; members: StoredCopy[] };

/** What the gateway offers for stored queries (`handlers::stored_queries::Offers`). */
export type StoredOffers = { registry: boolean; fanOut: boolean; admin: boolean };

/** The median and 95th percentile answer times (`views::members::Times`). */
export type Times = { p50Ms: number; p95Ms: number };

/** The last answer (`views::members::Answered`). */
export type Answered = { at: string; latencyMs: number };

/** One hour of an answer-time chart (`views::members::Point`). */
export type HourPoint = {
    start: string;
    answered: number;
    unanswered: number;
    meanMs: number | null;
    maxMs: number | null;
};

/** Whether the gateway asks a member (`views::members::Membership`). */
export type Membership = 'active' | 'partial' | 'suspended';

/** One endpoint of a node (`views::members::EndpointRow`). */
export type EndpointRow = {
    id: string;
    health: Health;
    times: Times | null;
    lastAnswer: Answered | null;
    url: string | null;
};

/** One node (`views::members::NodeRow`). */
export type NodeRow = {
    id: string;
    organisation: string;
    organisationName: string | null;
    systemId: string | null;
    product: string | null;
    version: string | null;
    health: Health;
    times: Times | null;
    lastAnswer: Answered | null;
    endpoints: EndpointRow[];
    series: HourPoint[];
    membership: Membership;
};

/** One organisation (`views::members::OrganisationRow`). */
export type OrganisationRow = {
    id: string;
    name: string | null;
    health: Health;
    nodes: string[];
    times: Times | null;
    membership: Membership;
    series: HourPoint[];
};

/** The organisations and nodes (`views::members::Members`). */
export type Members = { organisations: OrganisationRow[]; nodes: NodeRow[]; replica: string };

/** One node of the topology (`views::topology::TopologyNode`). */
export type TopologyNode = { id: string; health: Health; times: Times | null; lastAnswer: Answered | null };

/** One organisation of the topology and its nodes (`views::topology::TopologyOrganisation`). */
export type TopologyOrganisation = {
    id: string;
    name: string | null;
    health: Health;
    times: Times | null;
    nodes: TopologyNode[];
};

/** The federation as the Topology page draws it (`views::topology::Topology`). */
export type Topology = { federation: string; replica: string; organisations: TopologyOrganisation[] };

/** What a probe showed (`views::members::Probed`). */
export type Probed = { node: string; health: Health; latencyMs: number | null; status: number | null };

/** Who provides a member (`ferrotask_operator_api::console::Owner`). */
export type Owner = 'file' | 'directory' | 'console' | 'gateway' | 'store';

/** Where a member the console holds stands (`ferrotask_operator_api::console::ConsoleState`). */
export type ConsoleState = 'running' | 'pending' | 'removing' | 'shadowed';

/** One member and its owner (`views::ownership::OwnedNode`). */
export type OwnedNode = {
    node: string;
    organisation: string;
    organisationName: string | null;
    systemId: string;
    product: string | null;
    owner: Owner;
    state: ConsoleState | null;
    suspended: boolean;
    endpoints: string[];
};

/** Who owns each member (`views::ownership::Ownership`). */
export type Ownership = { head: number | null; running: number | null; nodes: OwnedNode[] };

/** The revision a change saved (`handlers::membership::Saved`). */
export type Saved = { revision: number; change: 'added' | 'edited' | 'removed' };

/** How the gateway signs in to an endpoint (`views::credentials::Method`). */
export type CredentialsMethod = 'oauth' | 'mutualTls' | 'basic' | 'other';

/** The settings of credentials the console holds (`views::credentials::Settings`). */
export type CredentialsSettings = {
    method: CredentialsMethod | null;
    server: string | null;
    clientId: string | null;
    scope: string | null;
    certificateBound: boolean;
    user: string | null;
};

/** One endpoint's onward credentials, its secrets named by key alone (`views::credentials::Credentials`). */
export type Credentials = {
    endpoint: string;
    owner: Owner;
    state: ConsoleState | null;
    settings: CredentialsSettings | null;
    secrets: string[];
};

/** Where a route to a node comes from (`ferrotask_operator_api::operator::RouteSource`). */
export type RouteSource = 'member' | 'registered' | 'learned' | 'withdrawn';

/** One `creating_system_id` route to a node (`views::routing::Route`). */
export type Route = { creatingSystemId: string; node: string; endpoint: string | null; source: RouteSource };

/** Every service of one dependency report (`views::services::Services`). */
export type Services = { replica: string | null; services: Service[] };

/** One service of one dependency report (`views::services::Observed`). */
export type ObservedService = { replica: string | null; service: Service | null };

/** One integrity incident the replica keeps (`views::integrity::Incident`). */
export type Incident = {
    sequence: number;
    kind: string;
    at: string;
    nodes: string[];
    endpoints: string[];
    creatingSystemId: string | null;
    detection: string | null;
    clearable: boolean;
};

/** Who made a clear (`views::integrity::Clearer`). */
export type Clearer = { kind: 'operator'; subject: string } | { kind: 'loopback' } | { kind: 'other' };

/** One clear of a collision (`views::integrity::Resolution`). */
export type Resolution = {
    at: string;
    incidents: number[];
    kinds: string[];
    claimants: string[];
    by: Clearer;
    reason: string;
};

/** The Integrity page (`views::integrity::Integrity`). */
export type Integrity = {
    replica: string | null;
    open: Incident[];
    resolved: Resolution[];
    counts: { kind: string; count: number }[];
};

/** What a clear forgot (`views::integrity::Cleared`). */
export type Cleared = { sequence: number; held: 'collision' | 'owner' | 'nothing'; claimants: string[] };

/** What the consent pre-filter's denials did to a request (`ferrotask_operator_api::consent::ConsentOutcome`). */
export type ConsentOutcome = 'refused' | 'excluded' | 'emergency';

/** Every outcome, in the order the figures count them. */
export const consentOutcomes: readonly ConsentOutcome[] = ['refused', 'excluded', 'emergency'];

/** One decision of the pre-filter (`views::consent::Decision`). */
export type ConsentDecision = {
    query: string;
    at: string;
    client: string | null;
    purposes: string[];
    outcome: ConsentOutcome;
    nodes: string[];
    candidates: number;
};

/** One page of the decisions with the figures of the last day (`views::consent::Decisions`). */
export type ConsentDecisions = {
    rows: ConsentDecision[];
    total: number;
    asked: number;
    outcomes: Record<ConsentOutcome, number>;
    nodesExcluded: number;
    replica: string | null;
};

/** Where a setting's value comes from (`views::settings::SettingSource`). */
export type SettingSource = 'file' | 'environment' | 'set' | 'runtime' | 'default';

/** A setting's value and where it comes from (`views::consent::Valued`). */
export type Valued<T> = { value: T; source: SettingSource };

/** The settings that decide what callers learn of consent (`views::consent::CallersLearn`). */
export type CallersLearn = {
    revision: number | null;
    disclose: Valued<boolean> | null;
    emergency: Valued<string> | null;
    purposes: Valued<string[]> | null;
    approval: boolean;
};

/** A section of the running configuration (`ferrotask_operator_api::running::Section`). */
export type SettingsSectionName =
    | 'federation'
    | 'fan-out'
    | 'consent'
    | 'stored-queries'
    | 'access-log'
    | 'fhir'
    | 'authentication';

/** What a setting holds (`views::settings::SettingKind`). */
export type SettingKind = 'flag' | 'text' | 'whole' | 'secret';

/** One setting of the running configuration (`views::settings::SettingView`). */
export type SettingView = {
    key: string;
    kind: SettingKind;
    value: string | null;
    default: string | null;
    next: string | null;
    source: SettingSource;
    restart: boolean;
    editable: boolean;
    secret: { set: boolean; reference: string | null } | null;
};

/** The settings of one section (`views::settings::SectionView`). */
export type SettingsSection = { section: SettingsSectionName; approval: boolean; settings: SettingView[] };

/** The Settings page (`views::settings::GatewaySettings`). */
export type GatewaySettings = {
    managed: boolean;
    running: number | null;
    base: number | null;
    sections: SettingsSection[];
};

/** What a record of the audit trail records (`ferrotask_operator_api::audit::AuditKind`). */
export type AuditKind = 'access' | 'operator';

/** Every kind, in the order the facet lists them. */
export const auditKinds: readonly AuditKind[] = ['access', 'operator'];

/** How a recorded event ended (`ferrotask_operator_api::audit::AuditOutcome`). */
export type AuditOutcome = 'success' | 'minor-failure' | 'serious-failure' | 'major-failure';

/** Which outcomes the trail admits (`ferrotask_operator_api::audit::OutcomeFilter`). */
export type AuditOutcomeFilter = 'success' | 'failure';

/** Every outcome filter, in the order the facet lists them. */
export const auditOutcomeFilters: readonly AuditOutcomeFilter[] = ['success', 'failure'];

/** Where the gateway sends its records when it keeps no trail it can read (`AuditDestination`). */
export type AuditDestination = 'log' | 'off';

/** One record as the trail lists it (`views::audit::TrailRow`). */
export type AuditRow = {
    id: string;
    recorded: string;
    kind: AuditKind;
    event: string;
    eventCode: string;
    operation: string | null;
    revision: { event: string; id: string } | null;
    actor: string | null;
    purposes: string[];
    outcome: AuditOutcome;
    outcomeDescription: string | null;
    emergency: boolean;
    nodes: string[];
};

/** One purpose of use the facet offers (`views::audit::Purpose`). */
export type AuditPurpose = { code: string; label: string };

/** The trail as the page draws it (`views::audit::Trail`). */
export type AuditTrail =
    | { state: 'kept'; rows: AuditRow[]; total: number; purposes: AuditPurpose[] }
    | { state: 'too-many'; limit: number }
    | { state: 'not-kept'; destination: AuditDestination };

/** One record as its sheet shows it (`views::audit::RecordView`). */
export type AuditRecordView = AuditRow & {
    eventType: string;
    action: string | null;
    client: string | null;
    roles: string[];
    organisation: string | null;
    issuer: string | null;
    requestId: string | null;
    storedQuery: string | null;
    delivered: number | null;
    site: string | null;
    json: string;
};

/** One record's sheet (`views::audit::Sheet`). */
export type AuditSheet =
    | { state: 'kept'; record: AuditRecordView }
    | { state: 'not-kept'; destination: AuditDestination };

/** How the gateway verifies an issuer's tokens (`views::trust::Verified`). */
export type Verified = 'fetched' | 'file' | 'introspection';

/** One issuer on the trust list (`views::trust::Issuer`). */
export type TrustedIssuer = {
    iss: string;
    role: 'persons' | 'patients' | 'federation';
    audience: string[];
    verified: Verified;
    contactPoint: boolean;
};

/** Where a key of the signing key ring stands in its rotation (`trust::RotationState`). */
export type RotationState = 'current' | 'previous' | 'next';

/** One key the gateway publishes (`views::trust::Key`). */
export type PublishedKey = {
    kid: string | null;
    alg: string | null;
    thumbprint: string;
    signs: 'onward' | 'postQuantum' | 'client';
    state: RotationState | null;
};

/** What a certificate is for (`views::trust::Used`). */
export type CertificateUsed =
    | 'clientListener'
    | 'adminListener'
    | 'clientListenerAnchor'
    | 'adminListenerAnchor'
    | 'onward';

/** Where a certificate stands in its validity (`views::trust::Validity`). */
export type Validity = 'valid' | 'expiring' | 'expired' | 'notYetValid' | 'unreadable';

/** One certificate (`views::trust::Certificate`). */
export type TrustCertificate = {
    used: CertificateUsed;
    endpoint: string | null;
    subject: string;
    issuer: string;
    key: string;
    sha256: string;
    notAfter: string;
    validity: Validity;
    daysLeft: number | null;
};

/** The trust report, drawn (`views::trust::Trust`). */
export type Trust = {
    jwks: string | null;
    issuers: TrustedIssuer[];
    keys: PublishedKey[];
    certificates: TrustCertificate[];
    replica: string;
};

/** The gateway's self-description as `OPTIONS {base}/` answers it (`openehr_federation::options::OptionsRoot`). */
export type SelfDescription = {
    federation: {
        id: string;
        spec_version: string;
        aql: { fan_out: boolean };
        dedup: { default: string; modes: string[]; request_header?: string | null };
        timeout: { per_node_ms: number; overall_ms: number; policy: string };
        completeness: {
            default: string;
            best_effort: boolean;
            opt_in?: { header?: string | null; value?: string | null } | null;
        };
        paging: { offset_strategy: string; max_window?: number };
        aggregates: { decomposable: string[] };
        definition: {
            fan_out_template_upload: boolean;
            stored_query_registry?: boolean | null;
            stored_query_fan_out?: boolean | null;
        };
        localization: { on_failure: string; mode?: string };
        auth?: { jwks_uri?: string | null } | null;
        its_rest: { query: string; ehr: string; definition: string; demographic: string };
    };
    endpoints: { id: string; node_id?: string | null }[];
    manufacturer?: { name: string; postal_address: string; email: string; website: string };
    supported_until?: string | null;
};

/** Who saved a revision (`views::revisions::Saver`). */
export type Saver =
    | { kind: 'file' }
    | { kind: 'operator'; subject: string }
    | { kind: 'gateway' }
    | { kind: 'loopback' };

/** Where a revision came from (`ferrotask_operator_api::revision::Origin`). */
export type RevisionOrigin = 'file' | 'operator' | 'rollback' | 'import';

/** Where a revision stands against the running one (`views::revisions::RevisionState`). */
export type RevisionState = 'awaiting' | 'running' | 'notApplied' | 'earlier';

/** One revision as the history lists it (`views::revisions::RevisionRow`). */
export type RevisionRow = {
    id: number;
    base: number | null;
    origin: RevisionOrigin;
    restores: number | null;
    author: Saver;
    at: string;
    reason: string;
    state: RevisionState;
};

/** Where the configuration stands (`views::revisions::StandingView`). */
export type RevisionStanding = {
    current: number | null;
    previous: number | null;
    head: number | null;
    inStep: boolean;
    refused: number | null;
    needsRestart: string[];
    awaiting: { deadline: string; secondsLeft: number; resources: string[] } | null;
    review: { revision: number; approval: string[]; approvals: number; approved: boolean; confirms: string[] } | null;
};

/** One page of the history (`views::revisions::History`). */
export type RevisionHistory = { rows: RevisionRow[]; total: number };

/** One key a revision changes (`views::revisions::Change`). */
export type RevisionChange = {
    key: string;
    kind: 'added' | 'removed' | 'changed';
    from: string | null;
    to: string | null;
};

/** The revision the page opened (`views::revisions::Opened`). */
export type OpenedRevision = { revision: RevisionRow; changes: RevisionChange[] };

/** What a resource is (`views::resources::ResourceKind`). */
export type ResourceKind = 'member' | 'credentials' | 'binding' | 'storedQuery';

/** One resource and its owner (`views::resources::ResourceRow`). */
export type ResourceRow = {
    kind: ResourceKind;
    name: string;
    href: string | null;
    owner: 'file' | 'directory' | 'console' | 'gateway' | 'store';
    state: 'running' | 'pending' | 'removing' | 'shadowed' | null;
    approval: boolean;
};

/** Every resource (`views::resources::ResourceList`). */
export type ResourceList = { running: number | null; head: number | null; rows: ResourceRow[] };
