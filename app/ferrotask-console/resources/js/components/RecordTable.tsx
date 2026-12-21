// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

import { DataTable, type DataTableColumn } from '@ferrohealth/ui';
import type { ReactNode } from 'react';

/** A table of one kind of record, every row on one page. */
export function RecordTable<T extends object>({
    caption,
    columns,
    rows,
    rowId,
    empty,
}: Readonly<{
    caption: string;
    columns: DataTableColumn<T>[];
    rows: T[];
    rowId: (row: T) => string;
    empty: ReactNode;
}>) {
    return (
        <DataTable
            caption={caption}
            columns={columns}
            rows={rows}
            rowId={rowId}
            page={{ index: 0, size: 25, total: Math.min(rows.length, 25) }}
            sorting={[]}
            onPageChange={() => undefined}
            onSortingChange={() => undefined}
            empty={empty}
        />
    );
}
