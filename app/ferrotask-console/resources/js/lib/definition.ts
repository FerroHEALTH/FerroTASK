// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

/** A definition's name as a list or an axis shows it: its concept without its namespace or version. */
export function concept(definition: string): string {
    const name = definition.split('::').pop() ?? definition;
    return name.replace(/\.v\d+(\.\d+)*$/, '');
}
