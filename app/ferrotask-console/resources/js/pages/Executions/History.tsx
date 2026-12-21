// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

import { buttonVariants, PageHeader, pageSizes, type PageSize } from '@ferrohealth/ui';
import { Head, Link, router } from '@inertiajs/react';

import { executionCrumbs, HistoryTable } from '@/components/ExecutionParts';
import { FailureNote } from '@/components/FailureNote';
import { useConsoleMessages } from '@/lang';
import { short } from '@/lib/definition';
import { fill } from '@/lib/format';
import type { FrameProps } from '@/types/global';
import type { ExecutionPage } from '@/types/view';

/** The address of page `index` of the history of `uid`, `size` events to a page. */
function pageHref(uid: string, index: number, size: number): string {
    const query = new URLSearchParams();
    if (index > 0) query.append('page', String(index));
    if (size !== 25) query.append('size', String(size));
    const text = query.toString();
    return `/executions/${uid}/history${text ? `?${text}` : ''}`;
}

/** The page size the server answered with, as the table offers it. */
const pageSize = (size: number): PageSize => pageSizes.find((offered) => offered === size) ?? 25;

/** Every event of one execution in sequence order, a page at a time. */
export default function History({ page }: Readonly<{ page: ExecutionPage }>) {
    const t = useConsoleMessages();
    const x = t.execution;
    const execution = page.execution.state === 'read' ? page.execution.value : null;
    const history = page.history.state === 'read' ? page.history.value : null;
    const uid = execution?.uid ?? '';
    return (
        <>
            <Head title={fill(x.historyTitle, { execution: short(uid) })} />
            <div className="flex flex-col gap-6">
                <PageHeader
                    title={fill(x.historyTitle, { execution: short(uid) })}
                    description={x.historyPageLine}
                    secondary={
                        <Link href={`/executions/${uid}`} className={buttonVariants({ variant: 'outline' })}>
                            {x.backToExecution}
                        </Link>
                    }
                />
                {history ? (
                    <>
                        <HistoryTable
                            rows={history.rows}
                            caption={x.history}
                            empty={<p className="text-sm text-muted-foreground">{x.noEvents}</p>}
                            paging={{
                                page: { index: history.page, size: pageSize(history.size), more: history.more },
                                onPageChange: ({ index, size }) =>
                                    router.get(pageHref(uid, size === history.size ? index : 0, size)),
                            }}
                        />
                    </>
                ) : page.history.state === 'failed' ? (
                    <FailureNote failure={page.history.failure} />
                ) : null}
            </div>
        </>
    );
}

History.layout = ({ page }: Readonly<{ page: ExecutionPage }>): FrameProps => ({
    crumbs:
        page.execution.state === 'read'
            ? executionCrumbs(page.execution.value.uid, 'history')
            : [{ nav: 'executions', href: '/executions' }],
});
