// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

import {
    Button,
    buttonVariants,
    ConfirmDialog,
    DataTable,
    DefinitionList,
    EmptyState,
    Field,
    FieldDescription,
    FieldError,
    FieldLabel,
    PageHeader,
    PageTabs,
    StatCards,
    StatusBadge,
    Textarea,
    Tooltip,
    TooltipContent,
    TooltipTrigger,
    useFormat,
    type DataTableColumn,
    type Stat,
} from '@ferrohealth/ui';
import { Head, Link, router, usePage } from '@inertiajs/react';
import { CheckCircle2Icon, RefreshCwIcon } from 'lucide-react';
import { useId, useState } from 'react';

import { FailureNote } from '@/components/FailureNote';
import { useConsoleMessages } from '@/lang';
import { short } from '@/lib/definition';
import { fill } from '@/lib/format';
import type { FrameProps } from '@/types/global';
import type { Point, QueuesPage } from '@/types/view';

/** The lanes and the waiting commit points, each with its CDR status, refusal class and request id, never an error body. */
export default function Queues({ page }: Readonly<{ page: QueuesPage }>) {
    const t = useConsoleMessages();
    const q = t.queues;
    const { number, moment, time } = useFormat();
    const errors = usePage().props.errors as Record<string, string> | undefined;
    const reasonId = useId();
    const [selected, setSelected] = useState<string[]>([]);
    const [reason, setReason] = useState('');
    const [confirming, setConfirming] = useState<'release' | 'discard' | null>(null);
    const [processing, setProcessing] = useState(false);
    const report = page.report.state === 'read' ? page.report.value : null;
    const queues = report?.queues;
    const points = page.points.state === 'read' ? page.points.value : [];
    const held = page.tab === 'held';
    const visit = {
        preserveScroll: true,
        onStart: () => setProcessing(true),
        onFinish: () => setProcessing(false),
        onSuccess: () => {
            setSelected([]);
            setReason('');
            setConfirming(null);
        },
    };
    const decide = (outcome: 'release' | 'discard') =>
        router.post('/queues/held', { points: selected, outcome, reason }, visit);

    const stats: Stat[] = queues
        ? [
              {
                  id: 'pending',
                  label: q.pending,
                  value: number(queues.commitPending),
                  line:
                      queues.commitPending > 0 && report.nextAttempt
                          ? fill(q.pendingLine, { when: moment(report.nextAttempt) })
                          : q.pendingNone,
              },
              {
                  id: 'held',
                  label: q.held,
                  value: number(queues.held),
                  line: queues.held > 0 ? q.heldLine : q.heldNone,
              },
              {
                  id: 'dispatch',
                  label: q.dispatch,
                  value: number(queues.dispatchDue),
                  line: fill(q.dispatchLine, { open: number(queues.dispatchOpen), held: number(report.dispatchHeld) }),
              },
              {
                  id: 'timers',
                  label: q.timers,
                  value: number(queues.timersOverdue),
                  line: queues.oldestOverdue
                      ? fill(q.timersLine, { when: moment(queues.oldestOverdue) })
                      : fill(q.timersNone, { armed: number(queues.timersArmed) }),
              },
          ]
        : [];

    const next: DataTableColumn<Point> = {
        id: 'next',
        header: q.next,
        enableSorting: false,
        meta: { phone: 'hide' },
        cell: ({ row }) => (row.original.next ? <span className="tabular-nums">{time(row.original.next)}</span> : null),
    };
    const columns: DataTableColumn<Point>[] = [
        {
            id: 'point',
            header: q.point,
            enableSorting: false,
            cell: ({ row }) => <span className="font-mono text-sm">{short(row.original.id)}</span>,
        },
        ...(held
            ? [
                  {
                      id: 'execution',
                      header: q.execution,
                      enableSorting: false,
                      meta: { phone: 'under' as const },
                      cell: ({ row }: { row: { original: Point } }) =>
                          row.original.execution ? (
                              <Link
                                  href={`/executions/${row.original.execution}`}
                                  aria-label={fill(q.openExecution, { execution: short(row.original.execution) })}
                                  className="font-mono text-sm underline underline-offset-4"
                              >
                                  {short(row.original.execution)}
                              </Link>
                          ) : (
                              <span className="flex flex-col text-muted-foreground">
                                  <span>{q.fromDecision}</span>
                                  <span className="font-mono text-xs break-all">{row.original.decision}</span>
                              </span>
                          ),
                  },
              ]
            : []),
        {
            id: 'template',
            header: q.template,
            enableSorting: false,
            meta: { phone: 'under' },
            cell: ({ row }) => (
                <Tooltip>
                    <TooltipTrigger
                        render={<span tabIndex={0} />}
                        className="block max-w-[min(18rem,70vw)] truncate font-mono text-sm text-muted-foreground"
                    >
                        {row.original.template}
                    </TooltipTrigger>
                    <TooltipContent className="font-mono break-all">{row.original.template}</TooltipContent>
                </Tooltip>
            ),
        },
        {
            id: 'status',
            header: q.cdrStatus,
            enableSorting: false,
            meta: { phone: 'under' },
            cell: ({ row }) =>
                row.original.cdrStatus === null ? null : (
                    <StatusBadge tone={row.original.cdrStatus >= 500 ? 'bad' : 'warn'}>
                        {String(row.original.cdrStatus)}
                    </StatusBadge>
                ),
        },
        {
            id: 'refusal',
            header: held ? q.heldWhy : q.refusal,
            enableSorting: false,
            meta: { phone: held ? 'under' : 'hide' },
            // The server's class of a point whose key the CDR shows nothing of after a restore.
            cell: ({ row }) =>
                row.original.refusal === 'restored' ? q.restored : (row.original.refusal ?? (held ? q.byHalt : null)),
        },
        {
            id: 'request',
            header: q.request,
            enableSorting: false,
            meta: { phone: 'hide' },
            cell: ({ row }) => <span className="font-mono text-sm text-muted-foreground">{row.original.request}</span>,
        },
        ...(held ? [] : [next]),
    ];

    const actions = held ? (
        <div className="flex flex-wrap items-end gap-3">
            <Field className="min-w-64 flex-1">
                <FieldLabel htmlFor={reasonId}>{q.reason}</FieldLabel>
                <Textarea
                    id={reasonId}
                    rows={2}
                    value={reason}
                    maxLength={500}
                    onChange={(event) => setReason(event.target.value)}
                    aria-invalid={errors?.reason ? true : undefined}
                />
                <FieldDescription>{q.reasonHint}</FieldDescription>
                {errors?.reason ? <FieldError>{q.reason}</FieldError> : null}
            </Field>
            <Button
                variant="destructive"
                disabled={processing || reason.trim() === ''}
                onClick={() => setConfirming('discard')}
            >
                {q.discard(selected.length, number(selected.length))}
            </Button>
            <Button disabled={processing || reason.trim() === ''} onClick={() => setConfirming('release')}>
                {q.release(selected.length, number(selected.length))}
            </Button>
        </div>
    ) : (
        <Button disabled={processing} onClick={() => router.post('/queues/retry', { points: selected }, visit)}>
            {q.retry(selected.length, number(selected.length))}
        </Button>
    );

    const empty =
        page.points.state === 'failed' ? (
            <FailureNote failure={page.points.failure} />
        ) : held ? (
            <EmptyState icon={<CheckCircle2Icon aria-hidden="true" />} title={q.noHeld} description={q.noHeldLine} />
        ) : (
            <EmptyState
                icon={<CheckCircle2Icon aria-hidden="true" />}
                title={q.noPending}
                description={q.noPendingLine}
            />
        );

    return (
        <>
            <Head title={q.title} />
            <div className="flex flex-col gap-6">
                <PageHeader
                    title={q.title}
                    description={report ? fill(q.description, { when: time(report.measured) }) : undefined}
                    secondary={
                        <button
                            type="button"
                            className={buttonVariants({ variant: 'outline' })}
                            onClick={() => router.reload()}
                        >
                            <RefreshCwIcon aria-hidden="true" />
                            {q.refresh}
                        </button>
                    }
                />
                {page.report.state === 'failed' ? (
                    <FailureNote failure={page.report.failure} />
                ) : (
                    <StatCards stats={stats} />
                )}
                <section aria-labelledby="waiting" className="flex flex-col gap-3">
                    <h2 id="waiting" className="text-lg font-semibold">
                        {q.waiting}
                    </h2>
                    <PageTabs
                        label={q.tabsLabel}
                        tabs={[
                            { title: q.pending, href: '/queues', isActive: !held, count: queues?.commitPending },
                            { title: q.held, href: '/queues/held', isActive: held, count: queues?.held },
                        ]}
                    />
                    <DataTable
                        caption={q.caption}
                        columns={columns}
                        rows={points}
                        rowId={(row) => row.id}
                        page={{ index: 0, size: 25, total: Math.min(points.length, 25) }}
                        sorting={[]}
                        onPageChange={() => undefined}
                        onSortingChange={() => undefined}
                        empty={empty}
                        selection={{
                            selected,
                            onChange: setSelected,
                            label: (row) => fill(q.select, { point: short(row.id) }),
                            actions,
                        }}
                    />
                    <p className="text-sm text-muted-foreground">{q.bodyNote}</p>
                </section>
                {queues ? (
                    <section aria-labelledby="scheduler" className="flex flex-col gap-3">
                        <h2 id="scheduler" className="text-lg font-semibold">
                            {q.scheduler}
                        </h2>
                        <DefinitionList
                            items={[
                                {
                                    id: 'state',
                                    label: q.state,
                                    value: (
                                        <StatusBadge tone={queues.timersOverdue > 0 ? 'warn' : 'ok'}>
                                            {queues.timersOverdue > 0 ? q.behind : q.healthy}
                                        </StatusBadge>
                                    ),
                                },
                                { id: 'armed', label: q.armed, value: number(queues.timersArmed) },
                                { id: 'firing', label: q.firing, value: number(report.firing) },
                                { id: 'owed', label: q.owed, value: number(report.cancellationsOwed) },
                                { id: 'journal', label: q.journal, value: number(queues.journalUnpublished) },
                                {
                                    id: 'callbacks',
                                    label: t.overview.lane.callbacks,
                                    value: fill(t.overview.laneLine.callbacks, {
                                        failing: number(queues.deliveriesFailing),
                                    }),
                                },
                            ]}
                        />
                    </section>
                ) : null}
            </div>
            <ConfirmDialog
                open={confirming === 'release'}
                onOpenChange={(open) => setConfirming(open ? 'release' : null)}
                title={q.releaseTitle(selected.length, number(selected.length))}
                description={q.releaseLine}
                confirmLabel={q.confirmRelease}
                onConfirm={() => decide('release')}
                processing={processing}
            />
            <ConfirmDialog
                open={confirming === 'discard'}
                onOpenChange={(open) => setConfirming(open ? 'discard' : null)}
                title={q.discardTitle(selected.length, number(selected.length))}
                description={q.discardLine}
                confirmLabel={q.confirmDiscard}
                onConfirm={() => decide('discard')}
                destructive
                processing={processing}
            />
        </>
    );
}

Queues.layout = (): FrameProps => ({ crumbs: [{ nav: 'queues' }] });
