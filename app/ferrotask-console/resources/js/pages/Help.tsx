// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

import { HelpPage, useRecentRequests, type AboutSection } from '@ferrohealth/ui';
import { Head, usePage } from '@inertiajs/react';
import { ActivityIcon, FileCheckIcon, FlaskConicalIcon } from 'lucide-react';

import { useConsoleMessages } from '@/lang';
import { everyShortcut } from '@/lib/shortcuts';
import type { FrameProps } from '@/types/global';

/** The book every guide links into. */
const BOOK = 'https://ferrotask.eu/docs/';

/** The repository, whose documents the guides open. */
const REPO = 'https://github.com/FerroHEALTH/FerroTASK/blob/main/';

/** The release notes as plain text: a Markdown link keeps its text, so no address runs past the card. */
function plainNotes(notes: string): string {
    return notes.replaceAll(/\[([^\]]+)\]\([^)]+\)/g, '$1');
}

/** This build of the console (`about::About`). */
type Build = { commit: string; built: string; notes: string; components: { name: string; version: string }[] };

/** The documentation, what is new, the diagnostic and About, read from this build. */
export default function Help({ build }: Readonly<{ build: Build }>) {
    const t = useConsoleMessages();
    const h = t.help;
    const { product, site, requestId } = usePage().props;
    const requestIds = useRecentRequests(requestId ?? null);
    const diagnostic = `FerroTASK console ${product.version}${build.commit ? ` (${build.commit.slice(0, 10)})` : ''}`;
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
                        id: 'definition',
                        title: h.tasks.definition.title,
                        description: h.tasks.definition.description,
                        href: BOOK,
                        icon: <FileCheckIcon aria-hidden="true" />,
                    },
                    {
                        id: 'execution',
                        title: h.tasks.execution.title,
                        description: h.tasks.execution.description,
                        href: BOOK,
                        icon: <ActivityIcon aria-hidden="true" />,
                    },
                    {
                        id: 'module',
                        title: h.tasks.module.title,
                        description: h.tasks.module.description,
                        href: BOOK,
                        icon: <FlaskConicalIcon aria-hidden="true" />,
                    },
                ]}
                guides={[
                    { id: 'book', title: h.guides.book, href: BOOK },
                    { id: 'console', title: h.guides.console, href: `${REPO}docs/architecture.md#12-the-console` },
                    { id: 'deploy', title: h.guides.deploy, href: `${REPO}docs/deployment.md` },
                    { id: 'api', title: h.guides.api, href: `${REPO}app/ferrotask-server/openapi.json` },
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
