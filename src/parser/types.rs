use std::fmt::Debug;

pub type Span = std::ops::Range<usize>;

#[derive(Debug, Clone)]
pub struct Spanned<T: Debug + Clone> {
    pub inner: T,
    pub span: Span,
}

impl<T: Debug + Clone> Spanned<T> {
    pub fn map<F, U: Debug + Clone>(self, f: F) -> Spanned<U>
    where
        F: FnOnce(T) -> U,
    {
        Spanned::new(f(self.inner), self.span)
    }

    pub fn unwrap(self) -> T {
        self.inner
    }

    pub fn unwrap_ref(&self) -> &T {
        &self.inner
    }
}

impl<T: Debug + Clone> Spanned<T> {
    pub fn new(inner: T, span: Span) -> Self {
        Spanned { inner, span }
    }

    pub fn get_text<'a>(&self, src: &'a str) -> &'a str {
        &src[self.span.clone()]
    }
}

pub fn resolve_span_span<T: Clone + Debug>(span_span: &Span, spans: &Vec<Spanned<T>>) -> Span {
    let eof = spans.last().map_or(0, |token| token.span.end);
    let start = spans
        .get(span_span.start)
        .map_or(eof, |token| token.span.start);
    let end = if span_span.is_empty() {
        start
    } else {
        spans
            .get(span_span.end - 1)
            .map_or(eof, |token| token.span.end)
    };
    start..end
}

#[cfg(test)]
mod tests {
    use super::{resolve_span_span, Spanned};

    #[test]
    fn resolves_empty_and_endpoint_token_spans() {
        let tokens = vec![Spanned::new('a', 2..3), Spanned::new('b', 5..6)];
        assert_eq!(resolve_span_span(&(0..2), &tokens), 2..6);
        assert_eq!(resolve_span_span(&(1..1), &tokens), 5..5);
        assert_eq!(resolve_span_span(&(1..3), &tokens), 5..6);
        assert_eq!(resolve_span_span(&(2..3), &tokens), 6..6);
        assert_eq!(resolve_span_span::<char>(&(0..1), &vec![]), 0..0);
    }
}
