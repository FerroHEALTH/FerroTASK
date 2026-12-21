// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

import { buttonVariants, PageHeader } from '@ferrohealth/ui';
import { Head, Link } from '@inertiajs/react';

import { executionCrumbs, HistoryTable } from '@/components/ExecutionParts';
import { FailureNote } from '@/components/FailureNote';
import { StepPager } from '@/components/StepPager';
import { useConsoleMessages } from '@/lang';
import { short } from '@/lib/definition';
import { fill } from '@/lib/format';
import type { FrameProps } from '@/types/global';
import type { ExecutionPage } from '@/types/view';

/** The address of page `index` of the history of `uid`. */
const pageHref = (uid: string, index: number) =>
    index === 0 ? `/executions/${uid}/history` : `/executions/${uid}/history?page=${index}`;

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
                        />
                        <StepPager
                            page={history.page + 1}
                            previous={history.page > 0 ? pageHref(uid, history.page - 1) : null}
                            next={history.more ? pageHref(uid, history.page + 1) : null}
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
