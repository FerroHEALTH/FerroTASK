// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

import { HelpPage, StatusBadge, useRecentRequests, type AboutSection } from '@ferrohealth/ui';
import { Head, usePage } from '@inertiajs/react';
import { NetworkIcon, PlayIcon, ShieldCheckIcon } from 'lucide-react';

import { useConsoleMessages } from '@/lang';
import { fill } from '@/lib/format';
import { everyShortcut } from '@/lib/shortcuts';
import type { FrameProps } from '@/types/global';
import type { Deployment, Part } from '@/types/view';

/** The book every guide links into. */
const BOOK = 'https://ferrotask.eu/docs/';

/** The release notes as plain text: a Markdown link keeps its text, so no address runs past the card. */
function plainNotes(notes: string): string {
    return notes.replaceAll(/\[([^\]]+)\]\([^)]+\)/g, '$1');
}

/** This build of the console (`about::About`). */
type Build = { commit: string; built: string; notes: string; components: { name: string; version: string }[] };

/** The book, what is new, the diagnostic and About, read from this build and from the gateway. */
export default function Help({ build, gateway }: Readonly<{ build: Build; gateway: Part<Deployment> }>) {
    const t = useConsoleMessages();
    const h = t.help;
    const { product, site, requestId } = usePage().props;
    const requestIds = useRecentRequests(requestId ?? null);
    const gatewayLine =
        gateway.state === 'read'
            ? `${fill(h.gatewayVersion, { version: gateway.value.version })}, ${gateway.value.replica}`
            : h.unreachable;
    const diagnostic = [
        `FerroTASK console ${product.version}${build.commit ? ` (${build.commit.slice(0, 10)})` : ''}`,
        `${h.gateway}: ${gatewayLine}`,
    ].join('\n');
    const sections: AboutSection[] = [
        {
            id: 'console',
            title: h.console,
            facts: [
                { id: 'version', label: h.version, value: product.version },
                {
                    id: 'commit',
                    label: h.commit,
                    value: build.commit ? <code>{build.commit.slice(0, 10)}</code> : h.unnamed,
                },
                { id: 'built', label: h.built, value: build.built || h.unnamed },
                { id: 'licence', label: h.licence, value: 'Business Source License 1.1' },
                { id: 'organisation', label: h.organisation, value: site.organisation || '–' },
                { id: 'specifications', label: h.specifications, value: h.specificationList },
            ],
        },
        {
            id: 'gateway',
            title: h.gateway,
            facts: [
                {
                    id: 'gateway',
                    label: h.version,
                    value:
                        gateway.state === 'read' ? (
                            <StatusBadge tone="ok">{gatewayLine}</StatusBadge>
                        ) : (
                            <StatusBadge tone="bad">{h.unreachable}</StatusBadge>
                        ),
                },
                ...(gateway.state === 'read'
                    ? [
                          { id: 'replica', label: h.replica, value: gateway.value.replica },
                          {
                              id: 'profile',
                              label: h.profile,
                              value: gateway.value.production ? h.production : h.development,
                          },
                      ]
                    : []),
            ],
        },
        {
            id: 'components',
            title: h.components,
            facts: build.components.map((component) => ({
                id: component.name,
                label: component.name,
                value: <code>{component.version}</code>,
            })),
        },
    ];
    return (
        <>
            <Head title={h.about} />
            <HelpPage
                docsSearch={{ action: BOOK, param: 'search' }}
                tasks={[
                    {
                        id: 'organisation',
                        title: h.tasks.organisation.title,
                        description: h.tasks.organisation.description,
                        href: `${BOOK}operate/registry.html`,
                        icon: <NetworkIcon aria-hidden="true" />,
                    },
                    {
                        id: 'query',
                        title: h.tasks.query.title,
                        description: h.tasks.query.description,
                        href: `${BOOK}operate/queries-and-areas.html`,
                        icon: <PlayIcon aria-hidden="true" />,
                    },
                    {
                        id: 'integrity',
                        title: h.tasks.integrity.title,
                        description: h.tasks.integrity.description,
                        href: `${BOOK}operate/registry.html#clearing-a-held-collision`,
                        icon: <ShieldCheckIcon aria-hidden="true" />,
                    },
                ]}
                guides={[
                    { id: 'book', title: h.guides.book, href: BOOK },
                    { id: 'console', title: h.guides.console, href: `${BOOK}operate/operator-console.html` },
                    { id: 'deploy', title: h.guides.deploy, href: `${BOOK}operate/production.html` },
                    { id: 'api', title: h.guides.api, href: `${BOOK}integrate/client-contract.html` },
                ]}
                shortcuts={everyShortcut(t.shortcuts)}
                release={{
                    version: product.version,
                    notes: [plainNotes(build.notes) || h.noNotes],
                    allHref: 'https://github.com/FerroHEALTH/FerroTASK/blob/main/CHANGELOG.md',
                }}
                diagnostic={{
                    text: diagnostic,
                    requestIds,
                    supportHref: 'https://github.com/FerroHEALTH/FerroTASK/issues/new/choose',
                }}
                about={{ sections, text: diagnostic }}
            />
        </>
    );
}

Help.layout = (): FrameProps => ({ crumbs: [{ nav: 'help' }] });
