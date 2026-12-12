"""Shared empirical percentile, distribution and grouping rules for reports."""

from collections import defaultdict
import math
import statistics


def nearest_rank(values, fraction):
    """Select the ceil(n*q) rank, with fraction zero selecting the minimum."""
    ordered = sorted(values)
    return ordered[max(0, math.ceil(len(ordered) * fraction) - 1)]


def lower_index_percentile(ordered, fraction):
    """Select floor((n-1)*q) from ascending observations."""
    return ordered[math.floor(fraction * (len(ordered) - 1))]


def rounded_index_percentile(ordered, fraction):
    """Select round((n-1)*q) from ascending observations, with ties to even."""
    return ordered[round((len(ordered) - 1) * fraction)]


def capped_index_percentile(ordered, percent):
    """Select floor(n*p/100), capped at the last ascending observation."""
    return ordered[min(len(ordered) - 1, len(ordered) * percent // 100)]


def distribution(values):
    """Summarize nonempty observations without filtering or changing units."""
    return dict(median=statistics.median(values), minimum=min(values), maximum=max(values))


def group_by(rows, fields):
    """Group rows by the ordered field tuple, preserving input order within each group."""
    groups = defaultdict(list)
    for row in rows:
        groups[tuple(row[field] for field in fields)].append(row)
    return groups
