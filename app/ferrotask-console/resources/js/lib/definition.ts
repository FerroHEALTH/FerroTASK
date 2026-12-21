// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

/** A definition's name as a list or an axis shows it: its concept without its namespace or version. */
export function concept(definition: string): string {
    const name = definition.split('::').pop() ?? definition;
    return name.replace(/\.v\d+(\.\d+)*$/, '');
}

/** A definition's version as its `DEFINITION_ID` writes it, `4.1.0` of `org.example::sepsis.v4.1.0`, or `null` without one. */
export function version(definition: string): string | null {
    return /\.v(\d+(?:\.\d+)*)$/.exec(definition)?.[1] ?? null;
}

/** The first eight characters of a uid, the short form a list shows. */
export function short(uid: string): string {
    return uid.slice(0, 8);
}
