#!/usr/bin/env perl
# SPDX-FileCopyrightText: Cadasto B.V.
# SPDX-License-Identifier: BUSL-1.1
# Splits stdin into simple commands as the shell would, removing quotes and
# dropping redirections, comments and here-document bodies. Prints each
# command's words joined by 0x1f, the commands joined by 0x1e. The PreToolUse
# hooks in the directory above judge a command by these words, so text inside
# an argument (an issue body, a sed string) is never read as a command.
use strict; use warnings;
local $/; my $s = <STDIN>; $s = "" unless defined $s;
my $n = length $s; my $i = 0; my $SQ = chr 39;
my (@cmds, @words, @pending); my $w = ""; my $in = 0; my $skip = 0; my $doc = 0;
sub word_end {
  if ($in) {
    if ($doc) { push @pending, [$w, $doc == 2]; $doc = 0 }
    elsif ($skip) { $skip = 0 }
    else { push @words, $w }
  }
  $w = ""; $in = 0;
}
sub cmd_end { word_end(); push @cmds, join("\x1f", @words) if @words; @words = () }
sub subst_end {
  my ($j) = @_; my $d = 0;
  while ($j < $n) {
    my $c = substr($s, $j, 1);
    if ($c eq "\\") { $j += 2; next }
    if ($c eq $SQ) { my $k = index($s, $SQ, $j + 1); return $n if $k < 0; $j = $k + 1; next }
    if ($c eq "\"") {
      $j++;
      while ($j < $n && substr($s, $j, 1) ne "\"") { $j++ if substr($s, $j, 1) eq "\\"; $j++ }
      $j++; next;
    }
    if ($c eq "(") { $d++ } elsif ($c eq ")") { $d--; return $j + 1 if $d == 0 }
    $j++;
  }
  return $n;
}
while ($i < $n) {
  my $c = substr($s, $i, 1);
  if ($c eq "\\") {
    if (substr($s, $i + 1, 1) ne "\n") { $w .= substr($s, $i + 1, 1); $in = 1 }
    $i += 2; next;
  }
  if ($c eq $SQ) {
    my $k = index($s, $SQ, $i + 1); $k = $n if $k < 0;
    $w .= substr($s, $i + 1, $k - $i - 1); $in = 1; $i = $k + 1; next;
  }
  if ($c eq "\"") {
    $in = 1; $i++;
    while ($i < $n) {
      my $d = substr($s, $i, 1);
      last if $d eq "\"";
      if ($d eq "\\" && index("\$`\"\\\n", substr($s, $i + 1, 1)) >= 0) {
        $w .= substr($s, $i + 1, 1); $i += 2; next;
      }
      if ($d eq "\$" && substr($s, $i + 1, 1) eq "(") {
        my $e = subst_end($i); $w .= substr($s, $i, $e - $i); $i = $e; next;
      }
      $w .= $d; $i++;
    }
    $i++; next;
  }
  if ($c eq "\$" && substr($s, $i + 1, 1) eq "(") {
    my $e = subst_end($i); $w .= substr($s, $i, $e - $i); $in = 1; $i = $e; next;
  }
  if ($c eq "`") {
    my $k = index($s, "`", $i + 1); $k = $n - 1 if $k < 0;
    $w .= substr($s, $i, $k - $i + 1); $in = 1; $i = $k + 1; next;
  }
  if ($c eq "#" && !$in) { my $k = index($s, "\n", $i); $i = $k < 0 ? $n : $k; next }
  if ($c eq " " || $c eq "\t") { word_end(); $i++; next }
  if ($c eq "\n") {
    cmd_end(); $i++;
    for my $h (@pending) {
      my ($delim, $tabs) = @$h;
      while ($i < $n) {
        my $k = index($s, "\n", $i); $k = $n if $k < 0;
        my $line = substr($s, $i, $k - $i); $i = $k + 1;
        $line =~ s/^\t+// if $tabs;
        last if $line eq $delim;
      }
    }
    @pending = (); next;
  }
  if (index(";&|()", $c) >= 0) { cmd_end(); $i++; next }
  if ($c eq "<" || $c eq ">") {
    if ($in && $w =~ /^\d+$/) { $w = ""; $in = 0 } else { word_end() }
    my $k = $i; $k++ while $k < $n && index("<>&", substr($s, $k, 1)) >= 0;
    my $op = substr($s, $i, $k - $i);
    if ($op eq "<<") {
      my $tabs = substr($s, $k, 1) eq "-"; $k++ if $tabs; $doc = $tabs ? 2 : 1;
    } else { $skip = 1 }
    $i = $k; next;
  }
  $w .= $c; $in = 1; $i++;
}
cmd_end();
print join("\x1e", @cmds);
