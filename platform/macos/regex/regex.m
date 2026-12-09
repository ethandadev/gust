#import <Foundation/Foundation.h>
#include <stddef.h>

// Parse only ASCII class atoms for the deterministic repeated-class subset.
static int class_atom(const char *p, size_t n, size_t *cursor) {
    if (*cursor >= n) return -1;
    unsigned char c = (unsigned char)p[(*cursor)++];
    if (c != '\\') return c < 128 ? c : -1;
    if (*cursor >= n) return -1;
    c = (unsigned char)p[(*cursor)++];
    if (c == 'r') return '\r';
    if (c == 'n') return '\n';
    if (c == 't') return '\t';
    if (c == 'u') {
        unsigned value = 0;
        for (int j = 0; j < 4; j++) {
            if (*cursor >= n) return -1;
            unsigned char h = (unsigned char)p[(*cursor)++];
            int digit = h >= '0' && h <= '9' ? h - '0' : h >= 'a' && h <= 'f' ? h - 'a' + 10 : h >= 'A' && h <= 'F' ? h - 'A' + 10 : -1;
            if (digit < 0) return -1;
            value = value * 16 + (unsigned)digit;
        }
        return value < 128 ? (int)value : -1;
    }
    return -1;
}

// Each starred class must be followed by an ASCII literal that the class
// cannot consume, even after case folding. This makes the boundary unique.
static BOOL deterministic_classes(const char *p, size_t n, unsigned flags) {
    if (n == 0 || p[0] != '^' || (flags & 2)) return NO;
    size_t i = 1;
    while (i < n) {
        unsigned char c = (unsigned char)p[i++];
        if (c == '$' && i == n) return YES;
        if (c != '[') {
            if (!((c >= 'A' && c <= 'Z') || (c >= 'a' && c <= 'z') || (c >= '0' && c <= '9') || c == ':' || c == '_' || c == '-')) return NO;
            continue;
        }
        BOOL chars[128] = {0};
        if (i < n && p[i] == '^') return NO;
        BOOL any = NO;
        while (i < n && p[i] != ']') {
            if (p[i] == '[') return NO;
            int start = class_atom(p, n, &i);
            if (start < 0) return NO;
            int end = start;
            if (i < n && p[i] == '-' && i + 1 < n && p[i + 1] != ']') {
                i++;
                end = class_atom(p, n, &i);
                if (end < start) return NO;
            }
            for (int ch = start; ch <= end; ch++) chars[ch] = YES;
            any = YES;
        }
        if (!any || i >= n || p[i++] != ']' || i >= n || p[i++] != '*' || i >= n) return NO;
        unsigned char next = (unsigned char)p[i];
        if (!((next >= 'A' && next <= 'Z') || (next >= 'a' && next <= 'z') || (next >= '0' && next <= '9') || next == ':' || next == '_' || next == '-')) return NO;
        if (chars[next]) return NO;
        if ((flags & 1) && next >= 'a' && next <= 'z' && chars[next - 'a' + 'A']) return NO;
        if ((flags & 1) && next >= 'A' && next <= 'Z' && chars[next - 'A' + 'a']) return NO;
    }
    return YES;
}

// Deliberately restrict Foundation's backtracking engine to a linear-time
// subset: no groups, backreferences, counted repetitions or quantified
// alternations, and at most one repetition operator per pattern.
int gust_regex_match(const char *pattern, size_t pattern_len, const char *input,
                     size_t input_len, unsigned flags, size_t start_utf16,
                     size_t *match_start, size_t *match_end) {
    if (pattern_len > 4096 || input_len > 4096) return -1;
    BOOL in_class = NO, escaped = NO, alternate = NO;
    unsigned quantifiers = 0;
    for (size_t i = 0; i < pattern_len; i++) {
        unsigned char c = (unsigned char)pattern[i];
        if (escaped) {
            if ((c >= '1' && c <= '9') || c == 'k' || c == 'p' || c == 'P' || c == 'b' || c == 'B') return -1;
            escaped = NO; continue;
        }
        if (c == '\\') { escaped = YES; continue; }
        if (c == '[' && !in_class) { in_class = YES; continue; }
        if (c == ']' && in_class) { in_class = NO; continue; }
        if (in_class) continue;
        if (c == '(' || c == ')' || c == '{' || c == '}') return -1;
        if (c == '|') alternate = YES;
        if (c == '*' || c == '+' || c == '?') quantifiers++;
    }
    if (escaped || in_class || (alternate && quantifiers)) return -1;
    if (quantifiers > 1 && !deterministic_classes(pattern, pattern_len, flags)) return -1;
    @autoreleasepool {
        NSString *p = [[NSString alloc] initWithBytes:pattern length:pattern_len encoding:NSUTF8StringEncoding];
        NSString *s = [[NSString alloc] initWithBytes:input length:input_len encoding:NSUTF8StringEncoding];
        if (!p || !s) return -1;
        NSRegularExpressionOptions options = 0;
        if (flags & 1) options |= NSRegularExpressionCaseInsensitive;
        if (flags & 2) options |= NSRegularExpressionAnchorsMatchLines;
        if (flags & 4) options |= NSRegularExpressionDotMatchesLineSeparators;
        NSRegularExpression *regex = [NSRegularExpression regularExpressionWithPattern:p options:options error:nil];
        if (!regex) return -1;
        if (start_utf16 > s.length) return 0;
        NSMatchingOptions matching = (flags & 8) ? NSMatchingAnchored : 0;
        NSTextCheckingResult *result = [regex firstMatchInString:s options:matching range:NSMakeRange(start_utf16, s.length - start_utf16)];
        if (!result) return 0;
        *match_start = result.range.location;
        *match_end = NSMaxRange(result.range);
        return 1;
    }
}
