// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

import {
    AppShell,
    LinkProvider,
    useSessionWatch,
    type CommandSection,
    type LinkProps,
    type NavGroup,
    toast,
} from '@ferrohealth/ui';
import { Link, router, usePage } from '@inertiajs/react';
import { ClockIcon, FileStackIcon, LayoutGridIcon, LifeBuoyIcon, PlayIcon, SlidersHorizontalIcon } from 'lucide-react';
import { useEffect, useState, type ReactNode } from 'react';

import { languages, useConsoleMessages } from '@/lang';
import { fill } from '@/lib/format';
import { product, siblings } from '@/lib/brand';
import { changeLanguage, isSignedIn, signOut } from '@/lib/session';
import { generalShortcuts, goToKeys } from '@/lib/shortcuts';
import type { FrameCrumb } from '@/types/global';

/** An Inertia visit for every link the shell draws. Prefetch stays off. */
function InertiaLink(props: Readonly<LinkProps>) {
    return <Link {...props} />;
}

/** Whether `href` is the page `url` shows, or a page under it. */
export function within(url: string, href: string): boolean {
    const path = url.split('?')[0] ?? url;
    return href === '/' ? path === '/' : path === href || path.startsWith(`${href}/`);
}

/** The sidebar of the canvas's FerroTASK navigation, each page listed once it is built. */
function useNav(url: string): NavGroup[] {
    const t = useConsoleMessages().nav;
    return [
        {
            label: t.operate,
            items: [
                {
                    title: t.overview,
                    href: '/',
                    icon: <LayoutGridIcon aria-hidden="true" />,
                    isActive: within(url, '/'),
                },
                {
                    title: t.executions,
                    href: '/executions',
                    icon: <PlayIcon aria-hidden="true" />,
                    isActive: within(url, '/executions'),
                },
                {
                    title: t.queues,
                    href: '/queues',
                    icon: <ClockIcon aria-hidden="true" />,
                    isActive: within(url, '/queues'),
                },
            ],
        },
        {
            label: t.author,
            items: [
                {
                    title: t.definitions,
                    icon: <FileStackIcon aria-hidden="true" />,
                    isActive: within(url, '/definitions'),
                    defaultOpen: true,
                    items: [
                        {
                            title: t.allDefinitions,
                            href: '/definitions',
                            isActive: (url.split('?')[0] ?? url) === '/definitions',
                        },
                        {
                            title: t.workPlans,
                            href: '/definitions/work-plans',
                            isActive: within(url, '/definitions/work-plans'),
                        },
                        {
                            title: t.modules,
                            href: '/definitions/modules',
                            isActive: within(url, '/definitions/modules'),
                        },
                        {
                            title: t.taskDefinitions,
                            href: '/definitions/task-definitions',
                            isActive: within(url, '/definitions/task-definitions'),
                        },
                    ],
                },
            ],
        },
    ];
}

/** The ⌘K menu's pages: every sidebar page, Preferences and Help, by its title. */
function useCommands(nav: readonly NavGroup[]): CommandSection[] {
    const t = useConsoleMessages().nav;
    const pages = nav.map((group) => ({
        heading: group.label ?? '',
        entries: group.items.flatMap((item) =>
            item.items
                ? item.items.map((entry) => ({ id: entry.href, title: entry.title, href: entry.href, icon: item.icon }))
                : [{ id: item.href, title: item.title, href: item.href, icon: item.icon }],
        ),
    }));
    return [
        ...pages,
        {
            heading: t.help,
            entries: [
                {
                    id: '/preferences',
                    title: t.preferences,
                    href: '/preferences',
                    icon: <SlidersHorizontalIcon aria-hidden="true" />,
                },
                { id: '/help', title: t.help, href: '/help', icon: <LifeBuoyIcon aria-hidden="true" /> },
            ],
        },
    ];
}

/** The pattern of an execution's uid, the one thing the command menu finds an execution by. */
const UID = /^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$/i;

/**
 * The command menu's sections for `query`: the pages whose title holds it, and the execution a
 * whole uid names, which the menu opens by that uid alone.
 */
export function found(
    sections: readonly CommandSection[],
    query: string,
    words: { heading: string; open: string },
): CommandSection[] {
    const asked = query.trim().toLowerCase();
    const pages = sections
        .map((section) => ({
            ...section,
            entries: section.entries.filter(
                (entry) => !asked || ('title' in entry && entry.title.toLowerCase().includes(asked)),
            ),
        }))
        .filter((section) => section.entries.length > 0);
    if (!UID.test(asked)) return pages;
    return [
        {
            heading: words.heading,
            entries: [
                {
                    id: `execution-${asked}`,
                    title: words.open.replace('{execution}', asked.slice(0, 8)),
                    href: `/executions/${asked}`,
                    icon: <PlayIcon aria-hidden="true" />,
                },
            ],
        },
        ...pages,
    ];
}

/** The console frame around every page of a signed-in operator. */
export function ConsoleLayout({ crumbs = [], children }: Readonly<{ crumbs?: FrameCrumb[]; children: ReactNode }>) {
    const page = usePage();
    const { operator, session, locale, site, preferences, notice, actionFailure } = page.props;
    const t = useConsoleMessages();
    const nav = useNav(page.url);
    const [query, setQuery] = useState('');
    const commands = found(useCommands(nav), query, { heading: t.nav.executions, open: t.executions.open });
    useEffect(() => {
        const words = notice ? t.notices[notice] : undefined;
        if (words) toast(words);
    }, [notice, t.notices]);
    useEffect(() => {
        if (!actionFailure) return;
        const words = t.failure[actionFailure.kind];
        if (words)
            toast(words, {
                description:
                    actionFailure.status === null
                        ? undefined
                        : fill(t.failure.status ?? '', { status: actionFailure.status }),
            });
    }, [actionFailure, t.failure]);
    useSessionWatch({
        session: session ?? null,
        isSignedIn,
        onEnded: () => window.location.assign('/session-expired'),
    });
    return (
        <LinkProvider link={InertiaLink}>
            <AppShell
                product={product}
                products={siblings(site?.products ?? [])}
                organisation={site?.organisation ?? ''}
                nav={nav}
                links={{
                    helpHref: '/help',
                    active: within(page.url, '/help') ? 'help' : undefined,
                }}
                account={{
                    viewer: operator
                        ? {
                              kind: 'person',
                              user: { name: operator.name ?? t.role, role: t.role },
                              profileHref: site?.profile_url ?? '/preferences',
                              signOut: signOut(),
                          }
                        : { kind: 'visitor', signInHref: '/sign-in' },
                    preferencesHref: '/preferences',
                    languages,
                    language: locale ?? 'en',
                    onLanguageChange: changeLanguage,
                }}
                crumbs={crumbs.map((crumb) => ({
                    href: crumb.href,
                    title: 'nav' in crumb ? t.nav[crumb.nav] : crumb.title,
                }))}
                commands={commands}
                commandQuery={query}
                onCommandQueryChange={setQuery}
                shortcuts={[{ heading: t.shortcuts.general, shortcuts: generalShortcuts(t.shortcuts) }]}
                goTo={goToKeys(t.shortcuts)}
                singleKeyShortcuts={preferences?.singleKeyShortcuts ?? true}
                onNavigate={(href) => router.visit(href)}
            >
                {children}
            </AppShell>
        </LinkProvider>
    );
}
