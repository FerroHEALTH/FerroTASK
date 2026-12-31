// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

import {
    Alert,
    AlertDescription,
    AlertTitle,
    Card,
    CardContent,
    CardDescription,
    CardHeader,
    CardTitle,
    CopyButton,
    DefinitionList,
    EmptyState,
    PageHeader,
    PageTabs,
    StatusBadge,
    useFormat,
    type DataTableColumn,
} from '@ferrohealth/ui';
import { Head, Link } from '@inertiajs/react';
import { FileStackIcon } from 'lucide-react';
import type { ReactNode } from 'react';

import { FailureNote } from '@/components/FailureNote';
import { RecordTable } from '@/components/RecordTable';
import { useConsoleMessages } from '@/lang';
import { definitionHref, lifecycleTone } from '@/lib/definition';
import { fill } from '@/lib/format';
import type { FrameCrumb, FrameProps } from '@/types/global';
import type {
    ApprovalRow,
    Automation,
    Definition,
    DefinitionHeading,
    DefinitionPage,
    DefinitionPageTab,
    Handled,
    MoveRow,
    Part,
} from '@/types/view';

/** The tabs of a definition's page, in the canvas's order. */
const TABS: readonly DefinitionPageTab[] = ['overview', 'approvals', 'automation', 'history'];

/** The list a definition of each kind belongs to, for the breadcrumb. */
const LIST = {
    workPlan: { nav: 'workPlans', href: '/definitions/work-plans' },
    taskDefinition: { nav: 'taskDefinitions', href: '/definitions/task-definitions' },
    module: { nav: 'modules', href: '/definitions/modules' },
} as const;

/** The lifecycle state of a definition as a badge, or the words for none declared. */
function Lifecycle({ definition }: Readonly<{ definition: Definition }>) {
    const t = useConsoleMessages().definitions;
    return definition.lifecycle ? (
        <StatusBadge tone={lifecycleTone(definition.lifecycle)}>
            {t.states[definition.lifecycle] ?? definition.lifecycle}
        </StatusBadge>
    ) : (
        <span className="text-muted-foreground">{t.noState}</span>
    );
}

/** A part of the page that read, or its failure. */
function Read<T>({ part, children }: Readonly<{ part: Part<T>; children: (value: T) => ReactNode }>) {
    return part.state === 'read' ? children(part.value) : <FailureNote failure={part.failure} />;
}

/** A titled card with an optional short line. */
function Section({ title, line, children }: Readonly<{ title: string; line?: string; children: ReactNode }>) {
    return (
        <Card>
            <CardHeader>
                <CardTitle>
                    <h2>{title}</h2>
                </CardTitle>
                {line ? <CardDescription>{line}</CardDescription> : null}
            </CardHeader>
            <CardContent>{children}</CardContent>
        </Card>
    );
}

/** The definitions a table lists by name, version and lifecycle state, `current` marked as this version. */
function DefinitionTable({
    caption,
    rows,
    current,
    empty,
}: Readonly<{ caption: string; rows: Definition[]; current?: string; empty: string }>) {
    const t = useConsoleMessages();
    const { moment } = useFormat();
    const columns: DataTableColumn<Definition>[] = [
        {
            id: 'version',
            header: t.definitions.version,
            cell: ({ row }) => (
                <span className="flex flex-col">
                    <Link
                        href={definitionHref(row.original.id)}
                        className="font-mono text-link underline-offset-4 hover:underline"
                    >
                        {row.original.version}
                    </Link>
                    {row.original.hash === current ? (
                        <span className="text-xs text-muted-foreground">{t.definition.history.thisVersion}</span>
                    ) : null}
                </span>
            ),
        },
        {
            id: 'lifecycle',
            header: t.definitions.lifecycle,
            meta: { phone: 'under' },
            cell: ({ row }) => <Lifecycle definition={row.original} />,
        },
        {
            id: 'uploaded',
            header: t.definitions.uploaded,
            meta: { phone: 'hide' },
            cell: ({ row }) => (
                <span className="tabular-nums text-muted-foreground">{moment(row.original.uploaded)}</span>
            ),
        },
    ];
    return (
        <RecordTable
            caption={caption}
            columns={columns}
            rows={rows}
            rowId={(row) => row.hash}
            empty={<EmptyState icon={<FileStackIcon aria-hidden="true" />} title={empty} />}
        />
    );
}

/** The approval records, each with its state, approver and what it covers. */
function RecordsTable({ rows }: Readonly<{ rows: ApprovalRow[] }>) {
    const t = useConsoleMessages().definition.records;
    const { moment } = useFormat();
    const columns: DataTableColumn<ApprovalRow>[] = [
        {
            id: 'record',
            header: t.record,
            cell: ({ row }) => t.kinds[row.original.kind] ?? row.original.kind,
        },
        {
            id: 'state',
            header: t.state,
            meta: { phone: 'under' },
            cell: ({ row }) => (
                <StatusBadge tone={row.original.inForce ? 'ok' : 'neutral'}>
                    {row.original.inForce ? t.inForce : t.recorded}
                </StatusBadge>
            ),
        },
        {
            id: 'approver',
            header: t.approver,
            meta: { phone: 'under' },
            cell: ({ row }) => <span className="break-all">{row.original.approver}</span>,
        },
        {
            id: 'role',
            header: t.role,
            meta: { phone: 'hide' },
            cell: ({ row }) => row.original.role ?? '',
        },
        {
            id: 'covers',
            header: t.covers,
            meta: { phone: 'hide' },
            cell: ({ row }) => <span className="font-mono text-xs">{row.original.covers.join(', ')}</span>,
        },
        {
            id: 'time',
            header: t.time,
            meta: { phone: 'hide' },
            cell: ({ row }) => <span className="tabular-nums text-muted-foreground">{moment(row.original.at)}</span>,
        },
    ];
    return (
        <RecordTable
            caption={t.caption}
            columns={columns}
            rows={rows}
            rowId={(row) => `${row.kind}-${row.uid}`}
            empty={<EmptyState icon={<FileStackIcon aria-hidden="true" />} title={t.empty} description={t.emptyLine} />}
        />
    );
}

/** The Overview: the facts, the description, the next step and what uses it. */
function Overview({ heading, usedBy }: Readonly<{ heading: DefinitionHeading; usedBy: Part<Definition[]> | null }>) {
    const t = useConsoleMessages();
    const x = t.definition;
    const { moment } = useFormat();
    const { definition } = heading;
    const step = x.next.steps[heading.next];
    return (
        <div className="grid gap-6 lg:grid-cols-[minmax(0,2fr)_minmax(0,1fr)]">
            <div className="flex flex-col gap-6">
                <Section title={x.facts}>
                    <DefinitionList
                        items={[
                            {
                                id: 'identifier',
                                label: x.identifier,
                                value: <span className="font-mono text-sm break-all">{definition.id}</span>,
                            },
                            {
                                id: 'kind',
                                label: t.definitions.kind,
                                value: definition.kind
                                    ? t.definitions.kinds[definition.kind]
                                    : t.definitions.unknownKind,
                            },
                            {
                                id: 'version',
                                label: t.definitions.version,
                                value: <span className="font-mono">{definition.version}</span>,
                            },
                            {
                                id: 'lifecycle',
                                label: t.definitions.lifecycle,
                                value: <Lifecycle definition={definition} />,
                            },
                            {
                                id: 'approval',
                                label: t.definitions.approval,
                                value: t.definitions.approvals[definition.approval] ?? definition.approval,
                            },
                            {
                                id: 'authors',
                                label: t.definitions.authors,
                                value: definition.authors.length > 0 ? definition.authors.join(', ') : x.noAuthors,
                            },
                            { id: 'uploaded', label: t.definitions.uploaded, value: moment(definition.uploaded) },
                            {
                                id: 'hash',
                                label: x.hash,
                                value: <span className="font-mono text-xs break-all">{definition.hash}</span>,
                            },
                            ...(heading.purpose ? [{ id: 'purpose', label: x.purpose, value: heading.purpose }] : []),
                            ...(heading.misuse ? [{ id: 'misuse', label: x.misuse, value: heading.misuse }] : []),
                            ...(heading.notStarted.length > 0
                                ? [
                                      {
                                          id: 'not-started',
                                          label: x.notStarted,
                                          value: (
                                              <div className="flex flex-col gap-1">
                                                  <span>
                                                      {heading.notStarted
                                                          .map(
                                                              (part) =>
                                                                  `${x.notStartedClasses[part.class] ?? part.class}: ${part.count}`,
                                                          )
                                                          .join(', ')}
                                                  </span>
                                                  {heading.notStarted.some(
                                                      (part) => part.class !== 'EXTERNAL_VARIABLE',
                                                  ) ? (
                                                      <span>{x.notStartedTasks}</span>
                                                  ) : null}
                                                  {heading.notStarted.some(
                                                      (part) => part.class === 'EXTERNAL_VARIABLE',
                                                  ) ? (
                                                      <span>{x.notStartedVariables}</span>
                                                  ) : null}
                                              </div>
                                          ),
                                      },
                                  ]
                                : []),
                        ]}
                    />
                </Section>
                {usedBy ? (
                    <Section title={x.usedBy.title}>
                        <Read part={usedBy}>
                            {(rows) => (
                                <DefinitionTable caption={x.usedBy.caption} rows={rows} empty={x.usedBy.empty} />
                            )}
                        </Read>
                    </Section>
                ) : null}
            </div>
            <Section title={x.next.title}>
                <div className="flex flex-col gap-3">
                    <p className="font-medium">{step?.title}</p>
                    <p className="text-sm text-muted-foreground">{step?.line}</p>
                    {heading.next === 'sign' ? (
                        <div className="flex flex-col gap-1">
                            <span className="text-sm">{x.next.digest}</span>
                            <span className="flex items-center gap-2">
                                <span className="font-mono text-xs break-all">{definition.hash}</span>
                                <CopyButton text={definition.hash} label={x.next.digest} iconOnly />
                            </span>
                        </div>
                    ) : null}
                </div>
            </Section>
        </div>
    );
}

/** The engine moves, each with whether a person confirms it and whether a grant lifts that. */
function MovesTable({ rows }: Readonly<{ rows: MoveRow[] }>) {
    const t = useConsoleMessages().definition.automation;
    const columns: DataTableColumn<MoveRow>[] = [
        {
            id: 'item',
            header: t.item,
            cell: ({ row }) =>
                row.original.item ?? <span className="font-mono text-xs break-all">{row.original.path}</span>,
        },
        {
            id: 'move',
            header: t.move,
            meta: { phone: 'under' },
            cell: ({ row }) => t.moveKinds[row.original.kind] ?? row.original.kind,
        },
        {
            id: 'confirms',
            header: t.confirms,
            meta: { phone: 'under' },
            cell: ({ row }) => (
                <StatusBadge tone={row.original.personConfirms ? 'info' : 'neutral'}>
                    {row.original.personConfirms ? t.yes : t.automatic}
                </StatusBadge>
            ),
        },
        {
            id: 'lifts',
            header: t.lifts,
            meta: { phone: 'hide' },
            cell: ({ row }) => {
                if (!row.original.personConfirms) return t.notNeeded;
                return row.original.authorisationLifts ? t.yes : t.no;
            },
        },
    ];
    return (
        <RecordTable
            caption={t.moves}
            columns={columns}
            rows={rows}
            rowId={(row) => `${row.kind}-${row.path}`}
            empty={<EmptyState icon={<FileStackIcon aria-hidden="true" />} title={t.noMoves} />}
        />
    );
}

/** The outputs and dispatches, each with its action class and handling. */
function HandledTable({ rows }: Readonly<{ rows: Handled[] }>) {
    const t = useConsoleMessages().definition.automation;
    const columns: DataTableColumn<Handled>[] = [
        {
            id: 'output',
            header: t.output,
            cell: ({ row }) => (
                <span className="font-mono text-sm break-all">
                    {row.original.output ?? row.original.operation ?? row.original.path}
                </span>
            ),
        },
        {
            id: 'class',
            header: t.actionClass,
            meta: { phone: 'under' },
            cell: ({ row }) => row.original.class ?? '',
        },
        {
            id: 'handling',
            header: t.handling,
            meta: { phone: 'under' },
            cell: ({ row }) => (
                <StatusBadge tone={row.original.handling === 'grantable' ? 'info' : 'neutral'}>
                    {t.handlings[row.original.handling] ?? row.original.handling}
                </StatusBadge>
            ),
        },
    ];
    return (
        <RecordTable
            caption={t.outputs}
            columns={columns}
            rows={rows}
            rowId={(row) => row.path}
            empty={<EmptyState icon={<FileStackIcon aria-hidden="true" />} title={t.noOutputs} />}
        />
    );
}

/** The Automation tab: the load report and the grants in force. */
function AutomationTab({
    heading,
    report,
    grants,
}: Readonly<{ heading: DefinitionHeading; report: Part<Automation>; grants: Part<ApprovalRow[]> }>) {
    const t = useConsoleMessages().definition.automation;
    const { moment } = useFormat();
    return (
        <div className="flex flex-col gap-6">
            <Read part={report}>
                {(read) => (
                    <>
                        {read.refusals.length > 0 ? (
                            <Alert variant="destructive">
                                <AlertTitle>{t.refusals}</AlertTitle>
                                <AlertDescription>
                                    <ul className="font-mono text-xs break-all">
                                        {read.refusals.map((refusal) => (
                                            <li key={refusal}>{refusal}</li>
                                        ))}
                                    </ul>
                                </AlertDescription>
                            </Alert>
                        ) : null}
                        {heading.definition.kind === 'module' ? null : (
                            <Section title={t.moves} line={t.movesLine}>
                                <MovesTable rows={read.moves} />
                            </Section>
                        )}
                        <Section title={t.outputs}>
                            <HandledTable rows={[...read.outputs, ...read.dispatches]} />
                        </Section>
                    </>
                )}
            </Read>
            <Section title={t.grants} line={t.grantsLine}>
                <Read part={grants}>
                    {(rows) =>
                        rows.length === 0 ? (
                            <p className="text-sm text-muted-foreground">{t.noGrants}</p>
                        ) : (
                            <ul className="flex flex-col gap-3">
                                {rows.map((grant) => (
                                    <li key={grant.uid} className="flex flex-col gap-1">
                                        <span className="font-medium">
                                            {grant.uid} ·{' '}
                                            <span className="font-mono text-sm">{grant.covers.join(', ')}</span>
                                        </span>
                                        <span className="text-sm text-muted-foreground">
                                            {grant.approver} · {moment(grant.at)}
                                        </span>
                                    </li>
                                ))}
                            </ul>
                        )
                    }
                </Read>
                <p className="mt-4 text-sm text-muted-foreground">{t.never}</p>
            </Section>
        </div>
    );
}

/** The History tab: every loaded version, and the records of this one oldest first. */
function HistoryTab({
    heading,
    versions,
    records,
}: Readonly<{ heading: DefinitionHeading; versions: Part<Definition[]>; records: Part<ApprovalRow[]> }>) {
    const t = useConsoleMessages();
    const x = t.definition.history;
    const { moment } = useFormat();
    const { definition } = heading;
    return (
        <div className="flex flex-col gap-6">
            <Section title={x.versions} line={x.versionsLine}>
                <Read part={versions}>
                    {(rows) => (
                        <DefinitionTable
                            caption={x.versions}
                            rows={rows}
                            current={definition.hash}
                            empty={t.definitions.empty.title}
                        />
                    )}
                </Read>
            </Section>
            <Section title={x.records} line={x.recordsLine}>
                <Read part={records}>
                    {(rows) => (
                        <ol className="flex flex-col gap-3">
                            <li className="flex flex-wrap justify-between gap-x-4">
                                <span className="font-medium">{fill(x.uploaded, { version: definition.version })}</span>
                                <span className="tabular-nums text-sm text-muted-foreground">
                                    {moment(definition.uploaded)}
                                </span>
                            </li>
                            {rows.toReversed().map((row) => (
                                <li key={`${row.kind}-${row.uid}`} className="flex flex-wrap justify-between gap-x-4">
                                    <span className="flex flex-col">
                                        <span className="font-medium">
                                            {t.definition.records.kinds[row.kind] ?? row.kind}
                                        </span>
                                        <span className="text-sm text-muted-foreground break-all">
                                            {[row.approver, row.role].filter(Boolean).join(' · ')}
                                        </span>
                                    </span>
                                    <span className="tabular-nums text-sm text-muted-foreground">{moment(row.at)}</span>
                                </li>
                            ))}
                        </ol>
                    )}
                </Read>
            </Section>
        </div>
    );
}

/** A definition's page: its heading, its tabs and the body of the tab asked for, with no patient data. */
export default function DefinitionShow({ page }: Readonly<{ page: DefinitionPage }>) {
    const t = useConsoleMessages();
    const x = t.definition;
    const { moment } = useFormat();
    if (page.definition.state === 'failed') {
        return <FailureNote failure={page.definition.failure} />;
    }
    const heading = page.definition.value;
    const { definition } = heading;
    const kind = definition.kind ? t.definitions.kinds[definition.kind] : t.definitions.unknownKind;
    const body = page.body;
    return (
        <>
            <Head title={heading.name} />
            <div className="flex flex-col gap-6">
                <PageHeader
                    title={heading.name}
                    description={fill(x.line, {
                        kind: kind ?? '',
                        version: definition.version,
                        when: moment(definition.uploaded),
                    })}
                    secondary={<CopyButton text={definition.id} label={x.copyId} iconOnly />}
                >
                    <div className="flex flex-wrap items-center gap-2">
                        <Lifecycle definition={definition} />
                        <StatusBadge tone={definition.approval === 'approved' ? 'ok' : 'neutral'}>
                            {t.definitions.approvals[definition.approval] ?? definition.approval}
                        </StatusBadge>
                    </div>
                </PageHeader>
                <PageTabs
                    label={x.tabsLabel}
                    tabs={TABS.map((tab) => ({
                        title: x.tabs[tab],
                        href: definitionHref(definition.id, tab),
                        isActive: tab === page.tab,
                    }))}
                />
                {body?.tab === 'overview' ? <Overview heading={heading} usedBy={body.usedBy} /> : null}
                {body?.tab === 'approvals' ? (
                    <Read part={body.records}>{(rows) => <RecordsTable rows={rows} />}</Read>
                ) : null}
                {body?.tab === 'automation' ? (
                    <AutomationTab heading={heading} report={body.report} grants={body.grants} />
                ) : null}
                {body?.tab === 'history' ? (
                    <HistoryTab heading={heading} versions={body.versions} records={body.records} />
                ) : null}
            </div>
        </>
    );
}

DefinitionShow.layout = ({ page }: Readonly<{ page: DefinitionPage }>): FrameProps => {
    const definitions: FrameCrumb = { nav: 'definitions', href: '/definitions' };
    if (page.definition.state === 'failed') return { crumbs: [definitions] };
    const { definition, name } = page.definition.value;
    const list: FrameCrumb[] = definition.kind ? [LIST[definition.kind]] : [];
    return { crumbs: [definitions, ...list, { title: name }] };
};
