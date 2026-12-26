//! The properties that WeasyPrint knows, and their initial values.

use super::color::{Color, Paint};
use super::value::{Unit, Value, list, word};

fn paint(color: Color) -> Value {
    super::value::paint(Paint::Color(color))
}

/// Each line has the property, its name, what is special about it, and its
/// initial value. `inherited` properties pass to children. The initial value
/// of `open` ones still has to be computed. `wrapper` properties of a table
/// apply to the box around it. `unsupported` ones cannot be declared.
macro_rules! properties {
    ($($variant:ident $name:literal [$($flag:ident)*] => $initial:expr;)*) => {
        #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
        #[repr(u8)]
        pub enum Property { $($variant),* }

        impl Property {
            pub const ALL: &'static [Property] = &[$(Property::$variant),*];

            pub fn name(self) -> &'static str {
                match self { $(Property::$variant => $name),* }
            }

            pub fn from_name(name: &str) -> Option<Property> {
                Some(match name { $($name => Property::$variant,)* _ => return None })
            }

            fn has(self, flag: &str) -> bool {
                match self { $(Property::$variant => [$(stringify!($flag)),*].contains(&flag)),* }
            }

            fn make_initial(self) -> Value {
                match self { $(Property::$variant => $initial),* }
            }
        }
    };
}

thread_local! {
    static INITIAL: Vec<Value> = Property::ALL.iter().map(|p| p.make_initial()).collect();
}

impl Property {
    pub fn is_inherited(self) -> bool {
        self.has("inherited")
    }

    pub fn is_initial_computed(self) -> bool {
        !self.has("open")
    }

    pub fn is_for_table_wrapper(self) -> bool {
        self.has("wrapper")
    }

    pub fn is_supported(self) -> bool {
        !self.has("unsupported")
    }

    pub fn initial(self) -> Value {
        INITIAL.with(|values| values[self as usize].clone())
    }

    /// `prefix` or `prefix-side` or `prefix-side-suffix`, for a side.
    pub fn of_side(prefix: &str, side: &str, suffix: &str) -> Property {
        let suffix = if suffix.is_empty() { String::new() } else { format!("-{suffix}") };
        let name = format!("{prefix}-{side}{suffix}");
        Property::from_name(&name).unwrap_or_else(|| unreachable!("no property {name}"))
    }
}

properties! {
    AlignContent "align-content" [] => list([word("normal")]);
    AlignItems "align-items" [] => list([word("normal")]);
    AlignSelf "align-self" [] => list([word("auto")]);
    Anchor "anchor" [] => Value::None;
    Appearance "appearance" [] => word("none");
    BackgroundAttachment "background-attachment" [] => list([word("scroll")]);
    BackgroundClip "background-clip" [] => list([word("border-box")]);
    BackgroundColor "background-color" [] => paint(Color::TRANSPARENT);
    BackgroundImage "background-image" [] => list([list([word("none"), Value::None])]);
    BackgroundOrigin "background-origin" [] => list([word("padding-box")]);
    BackgroundPosition "background-position" [] => list([list([word("left"), Value::Dim(0.0, Unit::Percent), word("top"), Value::Dim(0.0, Unit::Percent)])]);
    BackgroundRepeat "background-repeat" [] => list([list([word("repeat"), word("repeat")])]);
    BackgroundSize "background-size" [] => list([list([word("auto"), word("auto")])]);
    BleedBottom "bleed-bottom" [open] => word("auto");
    BleedLeft "bleed-left" [open] => word("auto");
    BleedRight "bleed-right" [open] => word("auto");
    BleedTop "bleed-top" [open] => word("auto");
    BlockEllipsis "block-ellipsis" [inherited] => word("none");
    BookmarkLabel "bookmark-label" [] => list([list([word("content"), word("text")])]);
    BookmarkLevel "bookmark-level" [] => word("none");
    BookmarkState "bookmark-state" [] => word("open");
    BorderBottomColor "border-bottom-color" [open] => super::value::paint(Paint::Current);
    BorderBottomLeftRadius "border-bottom-left-radius" [] => list([Value::Dim(0.0, Unit::Px), Value::Dim(0.0, Unit::Px)]);
    BorderBottomRightRadius "border-bottom-right-radius" [] => list([Value::Dim(0.0, Unit::Px), Value::Dim(0.0, Unit::Px)]);
    BorderBottomStyle "border-bottom-style" [] => word("none");
    BorderBottomWidth "border-bottom-width" [open] => Value::Int(3);
    BorderCollapse "border-collapse" [inherited] => word("separate");
    BorderImageOutset "border-image-outset" [] => list([Value::Dim(0.0, Unit::None), Value::Dim(0.0, Unit::None), Value::Dim(0.0, Unit::None), Value::Dim(0.0, Unit::None)]);
    BorderImageRepeat "border-image-repeat" [] => list([word("stretch"), word("stretch")]);
    BorderImageSlice "border-image-slice" [] => list([Value::Dim(100.0, Unit::Percent), Value::Dim(100.0, Unit::Percent), Value::Dim(100.0, Unit::Percent), Value::Dim(100.0, Unit::Percent), Value::None]);
    BorderImageSource "border-image-source" [] => list([word("none"), Value::None]);
    BorderImageWidth "border-image-width" [] => list([Value::Int(1), Value::Int(1), Value::Int(1), Value::Int(1)]);
    BorderLeftColor "border-left-color" [open] => super::value::paint(Paint::Current);
    BorderLeftStyle "border-left-style" [] => word("none");
    BorderLeftWidth "border-left-width" [open] => Value::Int(3);
    BorderRightColor "border-right-color" [open] => super::value::paint(Paint::Current);
    BorderRightStyle "border-right-style" [] => word("none");
    BorderRightWidth "border-right-width" [open] => Value::Int(3);
    BorderSpacing "border-spacing" [inherited] => list([Value::Int(0), Value::Int(0)]);
    BorderTopColor "border-top-color" [open] => super::value::paint(Paint::Current);
    BorderTopLeftRadius "border-top-left-radius" [] => list([Value::Dim(0.0, Unit::Px), Value::Dim(0.0, Unit::Px)]);
    BorderTopRightRadius "border-top-right-radius" [] => list([Value::Dim(0.0, Unit::Px), Value::Dim(0.0, Unit::Px)]);
    BorderTopStyle "border-top-style" [] => word("none");
    BorderTopWidth "border-top-width" [open] => Value::Int(3);
    Bottom "bottom" [wrapper] => word("auto");
    BoxDecorationBreak "box-decoration-break" [] => word("slice");
    BoxSizing "box-sizing" [] => word("content-box");
    BreakAfter "break-after" [wrapper] => word("auto");
    BreakBefore "break-before" [wrapper] => word("auto");
    BreakInside "break-inside" [] => word("auto");
    CaptionSide "caption-side" [inherited] => word("top");
    Clear "clear" [wrapper] => word("none");
    Clip "clip" [] => list([]);
    Color "color" [inherited] => paint(Color::BLACK);
    ColumnCount "column-count" [] => word("auto");
    ColumnFill "column-fill" [] => word("balance");
    ColumnGap "column-gap" [open] => word("normal");
    ColumnRuleColor "column-rule-color" [open] => super::value::paint(Paint::Current);
    ColumnRuleStyle "column-rule-style" [] => word("none");
    ColumnRuleWidth "column-rule-width" [open] => word("medium");
    ColumnSpan "column-span" [] => word("none");
    ColumnWidth "column-width" [] => word("auto");
    Content "content" [] => word("normal");
    Continue "continue" [] => word("auto");
    CounterIncrement "counter-increment" [wrapper] => word("auto");
    CounterReset "counter-reset" [wrapper] => list([]);
    CounterSet "counter-set" [wrapper] => list([]);
    Direction "direction" [inherited] => word("ltr");
    Display "display" [open] => list([word("inline"), word("flow")]);
    EmptyCells "empty-cells" [inherited] => word("show");
    FlexBasis "flex-basis" [] => word("auto");
    FlexDirection "flex-direction" [] => word("row");
    FlexGrow "flex-grow" [] => Value::Int(0);
    FlexShrink "flex-shrink" [] => Value::Int(1);
    FlexWrap "flex-wrap" [] => word("nowrap");
    Float "float" [wrapper] => word("none");
    FontFamily "font-family" [inherited] => list([word("serif")]);
    FontFeatureSettings "font-feature-settings" [inherited] => word("normal");
    FontKerning "font-kerning" [inherited] => word("auto");
    FontLanguageOverride "font-language-override" [inherited] => word("normal");
    FontSize "font-size" [inherited] => Value::Int(16);
    FontStretch "font-stretch" [inherited] => word("normal");
    FontStyle "font-style" [inherited] => word("normal");
    FontVariant "font-variant" [inherited unsupported] => word("normal");
    FontVariantAlternates "font-variant-alternates" [inherited] => word("normal");
    FontVariantCaps "font-variant-caps" [inherited] => word("normal");
    FontVariantEastAsian "font-variant-east-asian" [inherited] => word("normal");
    FontVariantLigatures "font-variant-ligatures" [inherited] => word("normal");
    FontVariantNumeric "font-variant-numeric" [inherited] => word("normal");
    FontVariantPosition "font-variant-position" [inherited] => word("normal");
    FontVariationSettings "font-variation-settings" [inherited] => word("normal");
    FontWeight "font-weight" [inherited] => Value::Int(400);
    FootnoteDisplay "footnote-display" [] => word("block");
    FootnotePolicy "footnote-policy" [] => word("auto");
    GridAutoColumns "grid-auto-columns" [] => list([word("auto")]);
    GridAutoFlow "grid-auto-flow" [] => list([word("row")]);
    GridAutoRows "grid-auto-rows" [] => list([word("auto")]);
    GridColumnEnd "grid-column-end" [] => word("auto");
    GridColumnStart "grid-column-start" [] => word("auto");
    GridRowEnd "grid-row-end" [] => word("auto");
    GridRowStart "grid-row-start" [] => word("auto");
    GridTemplateAreas "grid-template-areas" [] => word("none");
    GridTemplateColumns "grid-template-columns" [] => word("none");
    GridTemplateRows "grid-template-rows" [] => word("none");
    Height "height" [] => word("auto");
    HyphenateCharacter "hyphenate-character" [inherited] => word("‐");
    HyphenateLimitChars "hyphenate-limit-chars" [inherited] => list([Value::Int(5), Value::Int(2), Value::Int(2)]);
    HyphenateLimitZone "hyphenate-limit-zone" [inherited] => Value::Dim(0.0, Unit::Px);
    Hyphens "hyphens" [inherited] => word("manual");
    ImageOrientation "image-orientation" [] => word("from-image");
    ImageRendering "image-rendering" [inherited] => word("auto");
    ImageResolution "image-resolution" [inherited] => Value::Int(1);
    JustifyContent "justify-content" [] => list([word("normal")]);
    JustifyItems "justify-items" [] => list([word("normal")]);
    JustifySelf "justify-self" [] => list([word("auto")]);
    Lang "lang" [inherited] => Value::None;
    Left "left" [wrapper] => word("auto");
    LetterSpacing "letter-spacing" [inherited] => word("normal");
    LineHeight "line-height" [inherited] => word("normal");
    Link "link" [inherited] => Value::None;
    ListStyleImage "list-style-image" [inherited] => list([word("none"), Value::None]);
    ListStylePosition "list-style-position" [inherited] => word("outside");
    ListStyleType "list-style-type" [inherited] => word("disc");
    MarginBottom "margin-bottom" [wrapper] => Value::Dim(0.0, Unit::Px);
    MarginBreak "margin-break" [] => word("auto");
    MarginLeft "margin-left" [wrapper] => Value::Dim(0.0, Unit::Px);
    MarginRight "margin-right" [wrapper] => Value::Dim(0.0, Unit::Px);
    MarginTop "margin-top" [wrapper] => Value::Dim(0.0, Unit::Px);
    Marks "marks" [] => list([]);
    MaskBorderMode "mask-border-mode" [] => word("alpha");
    MaskBorderOutset "mask-border-outset" [] => list([Value::Dim(0.0, Unit::None), Value::Dim(0.0, Unit::None), Value::Dim(0.0, Unit::None), Value::Dim(0.0, Unit::None)]);
    MaskBorderRepeat "mask-border-repeat" [] => list([word("stretch"), word("stretch")]);
    MaskBorderSlice "mask-border-slice" [] => list([Value::Dim(100.0, Unit::Percent), Value::Dim(100.0, Unit::Percent), Value::Dim(100.0, Unit::Percent), Value::Dim(100.0, Unit::Percent), Value::None]);
    MaskBorderSource "mask-border-source" [] => list([word("none"), Value::None]);
    MaskBorderWidth "mask-border-width" [] => list([word("auto"), word("auto"), word("auto"), word("auto")]);
    MaxHeight "max-height" [] => Value::Dim(f64::INFINITY, Unit::Px);
    MaxLines "max-lines" [] => word("none");
    MaxWidth "max-width" [] => Value::Dim(f64::INFINITY, Unit::Px);
    MinHeight "min-height" [] => word("auto");
    MinWidth "min-width" [] => word("auto");
    ObjectFit "object-fit" [] => word("fill");
    ObjectPosition "object-position" [] => list([list([word("left"), Value::Dim(50.0, Unit::Percent), word("top"), Value::Dim(50.0, Unit::Percent)])]);
    Opacity "opacity" [wrapper] => Value::Int(1);
    Order "order" [] => Value::Int(0);
    Orphans "orphans" [inherited] => Value::Int(2);
    OutlineColor "outline-color" [open] => super::value::paint(Paint::Current);
    OutlineStyle "outline-style" [] => word("none");
    OutlineWidth "outline-width" [open] => Value::Int(3);
    Overflow "overflow" [wrapper] => word("visible");
    OverflowWrap "overflow-wrap" [inherited] => word("normal");
    PaddingBottom "padding-bottom" [] => Value::Dim(0.0, Unit::Px);
    PaddingLeft "padding-left" [] => Value::Dim(0.0, Unit::Px);
    PaddingRight "padding-right" [] => Value::Dim(0.0, Unit::Px);
    PaddingTop "padding-top" [] => Value::Dim(0.0, Unit::Px);
    Page "page" [] => word("auto");
    Position "position" [wrapper] => word("static");
    Quotes "quotes" [inherited] => word("auto");
    Right "right" [wrapper] => word("auto");
    RowGap "row-gap" [] => word("normal");
    Size "size" [] => list([Value::Num(793.7007874015749), Value::Num(1122.5196850393702)]);
    StringSet "string-set" [] => word("none");
    TabSize "tab-size" [inherited] => Value::Int(8);
    TableLayout "table-layout" [] => word("auto");
    TextAlignAll "text-align-all" [inherited] => word("start");
    TextAlignLast "text-align-last" [inherited] => word("auto");
    TextDecorationColor "text-decoration-color" [] => super::value::paint(Paint::Current);
    TextDecorationLine "text-decoration-line" [] => word("none");
    TextDecorationStyle "text-decoration-style" [] => word("solid");
    TextIndent "text-indent" [inherited] => Value::Dim(0.0, Unit::Px);
    TextOverflow "text-overflow" [] => word("clip");
    TextTransform "text-transform" [inherited] => word("none");
    Top "top" [wrapper] => word("auto");
    Transform "transform" [wrapper] => list([]);
    TransformOrigin "transform-origin" [wrapper] => list([Value::Dim(50.0, Unit::Percent), Value::Dim(50.0, Unit::Percent)]);
    UnicodeBidi "unicode-bidi" [unsupported] => word("normal");
    VerticalAlign "vertical-align" [wrapper] => word("baseline");
    Visibility "visibility" [inherited] => word("visible");
    WhiteSpace "white-space" [inherited] => word("normal");
    Widows "widows" [inherited] => Value::Int(2);
    Width "width" [] => word("auto");
    WordBreak "word-break" [inherited] => word("normal");
    WordSpacing "word-spacing" [inherited] => Value::Int(0);
    ZIndex "z-index" [wrapper] => word("auto");
}
