// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

import type { Tone } from '@ferrohealth/ui';

import type { LifecycleState } from '@/types/view';

/** The version a complete identifier ends in, with its modifier: `.v4.2.0-rc.1`. */
const VERSION = /\.v(\d+\.\d+\.\d+(?:-(?:alpha|beta|rc)\.\d+)?)$/;

/**
 * A definition's name as a list or an axis shows it: its concept without its namespace, its
 * Task Planning class or its version.
 */
export function concept(definition: string): string {
    const name = definition.split('::').pop() ?? definition;
    return name.replace(/^openEHR-PROC-[A-Z_]+\./, '').replace(VERSION, '');
}

/** A definition's version as its identifier writes it, `4.1.0` of `org.example::sepsis.v4.1.0`, or `null` without one. */
export function version(definition: string): string | null {
    return VERSION.exec(definition)?.[1] ?? null;
}

/** The first eight characters of a uid, the short form a list shows. */
export function short(uid: string): string {
    return uid.slice(0, 8);
}

/** The lifecycle states in the order an artefact goes through them. */
export const LIFECYCLE_STATES: readonly LifecycleState[] = [
    'development',
    'release_candidate',
    'published',
    'deprecated',
    'rejected',
];

/** The tone of a lifecycle state: released, offered, stopped, abandoned or being written. */
export function lifecycleTone(state: LifecycleState): Tone {
    switch (state) {
        case 'published':
            return 'ok';
        case 'release_candidate':
            return 'info';
        case 'deprecated':
            return 'warn';
        case 'rejected':
            return 'bad';
        case 'development':
            return 'neutral';
    }
}

/** The address of a definition's page on `tab`, the Overview when it names none. */
export function definitionHref(
    id: string,
    tab: 'overview' | 'approvals' | 'automation' | 'history' = 'overview',
): string {
    return tab === 'overview' ? `/definition/${id}` : `/definition/${id}/${tab}`;
}
