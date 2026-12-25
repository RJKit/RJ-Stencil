//! Select by text attributes or path geometry using the shared document model.
//! Querying selection does not modify the document or add an undo entry.

use crate::StencilApp;
use kurbo::{BezPath, PathEl};
use stencilcraft_doc::{Document, Shape};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SelectionMatch {
    SameFillAndStroke,
    SameStrokeWeight,
    FontFamily,
    FontFamilyStyle,
    FontFamilyStyleSize,
    FontSize,
    TextFill,
    TextStroke,
    ClippingMasks,
    StrayPoints,
    OpenPaths,
    TextObjects,
}

impl SelectionMatch {
    fn uses_text_reference(self) -> bool {
        matches!(
            self,
            Self::FontFamily
                | Self::FontFamilyStyle
                | Self::FontFamilyStyleSize
                | Self::FontSize
                | Self::TextFill
                | Self::TextStroke
        )
    }

    fn matches(self, doc: &Document, shape: &Shape, reference: Option<&Shape>) -> bool {
        match self {
            Self::ClippingMasks => shape.production.group.as_deref().is_some_and(|g| {
                g.kind
                    == stencilcraft_doc::GroupKind::Combine(stencilcraft_doc::CombineOp::Intersect)
            }),
            Self::StrayPoints => shape.text.is_none() && is_stray_point(&shape.path),
            Self::OpenPaths => has_open_contour(&shape.path),
            Self::TextObjects => shape.text.is_some(),
            Self::SameFillAndStroke => {
                let Some(reference) = reference else {
                    return false;
                };
                same_effective_colour(
                    doc,
                    shape.id,
                    &shape.production.fill_color,
                    reference.id,
                    &reference.production.fill_color,
                ) && has_closed_contour(&shape.path) == has_closed_contour(&reference.path)
                    && same_effective_colour(
                        doc,
                        shape.id,
                        &shape.production.line_color,
                        reference.id,
                        &reference.production.line_color,
                    )
            }
            Self::SameStrokeWeight => {
                let Some(reference) = reference else {
                    return false;
                };
                same_stroke_weight(
                    shape.production.stroke_width_mm,
                    reference.production.stroke_width_mm,
                )
            }
            _ => {
                let Some(reference) = reference else {
                    return false;
                };
                let (Some(a), Some(b)) = (&shape.text, &reference.text) else {
                    return false;
                };
                let family = a.font.family.eq_ignore_ascii_case(&b.font.family);
                let style = a.font.style.eq_ignore_ascii_case(&b.font.style);
                match self {
                    Self::FontFamily => family,
                    Self::FontFamilyStyle => family && style,
                    Self::FontFamilyStyleSize => family && style && a.size == b.size,
                    Self::FontSize => a.size == b.size,
                    Self::TextFill => same_colour(
                        &shape.production.fill_color,
                        &reference.production.fill_color,
                    ),
                    Self::TextStroke => same_colour(
                        &shape.production.line_color,
                        &reference.production.line_color,
                    ),
                    Self::SameFillAndStroke
                    | Self::SameStrokeWeight
                    | Self::ClippingMasks
                    | Self::StrayPoints
                    | Self::OpenPaths
                    | Self::TextObjects => false,
                }
            }
        }
    }
}

fn same_colour(a: &Option<String>, b: &Option<String>) -> bool {
    match (a, b) {
        (Some(a), Some(b)) => a.eq_ignore_ascii_case(b),
        (None, None) => true,
        _ => false,
    }
}

fn same_effective_colour(
    doc: &Document,
    a_id: u64,
    a: &Option<String>,
    b_id: u64,
    b: &Option<String>,
) -> bool {
    match (a, b) {
        (Some(a), Some(b)) => a.eq_ignore_ascii_case(b),
        (None, None) => {
            stencilcraft_engine::document::style_of_shape(doc, a_id)
                == stencilcraft_engine::document::style_of_shape(doc, b_id)
        }
        _ => false,
    }
}

fn same_stroke_weight(a: Option<f64>, b: Option<f64>) -> bool {
    match (a, b) {
        (None, None) => true,
        (Some(a), Some(b)) => (a - b).abs() <= 1e-6,
        _ => false,
    }
}

fn has_closed_contour(path: &BezPath) -> bool {
    path.elements()
        .iter()
        .any(|el| matches!(el, PathEl::ClosePath))
}

/// Isolated anchor point(s) with no drawing segments.
fn is_stray_point(path: &BezPath) -> bool {
    let mut has_move = false;
    for el in path.elements() {
        match el {
            PathEl::MoveTo(_) => has_move = true,
            PathEl::LineTo(_) | PathEl::QuadTo(_, _) | PathEl::CurveTo(_, _, _) => return false,
            PathEl::ClosePath => {}
        }
    }
    has_move
}

/// A compound path can have both closed and open contours; isolated move points are not
/// open drawing paths. Recognize actual drawing segments rather than testing the final element.
fn has_open_contour(path: &BezPath) -> bool {
    let mut drawing = false;
    for el in path.elements() {
        match el {
            PathEl::MoveTo(_) => {
                if drawing {
                    return true;
                }
            }
            PathEl::ClosePath => drawing = false,
            PathEl::LineTo(_) | PathEl::QuadTo(_, _) | PathEl::CurveTo(_, _, _) => drawing = true,
        }
    }
    drawing
}

impl StencilApp {
    pub(crate) fn select_matching(&mut self, kind: SelectionMatch) {
        let reference = if kind.uses_text_reference() {
            self.selected_shapes.iter().rev().find_map(|id| {
                self.engine
                    .doc
                    .get_shape(*id)
                    .filter(|shape| shape.text.is_some())
            })
        } else {
            self.selected_shapes
                .iter()
                .rev()
                .find_map(|id| self.engine.doc.get_shape(*id))
        };
        let ids: Vec<u64> = self
            .engine
            .doc
            .layers
            .iter()
            .filter(|layer| layer.visible && !layer.locked)
            .flat_map(|layer| layer.members.iter())
            .filter_map(|id| self.engine.doc.get_shape(*id))
            .filter(|shape| {
                stencilcraft_ui_egui::is_selectable(shape)
                    && kind.matches(&self.engine.doc, shape, reference)
            })
            .map(|shape| shape.id)
            .collect();
        self.set_selection(ids);
    }

    /// Selectable shapes from the previous non-empty selection.
    pub fn reselect_candidates(&self) -> Vec<u64> {
        self.last_selection
            .iter()
            .copied()
            .filter(|id| {
                self.engine
                    .doc
                    .get_shape(*id)
                    .is_some_and(stencilcraft_ui_egui::is_selectable)
            })
            .collect()
    }

    /// Whether Select › Reselect has a different, still-selectable selection to restore.
    pub fn can_reselect(&self) -> bool {
        let ids = self.reselect_candidates();
        !ids.is_empty() && ids != self.selected_shapes
    }

    /// Select › Reselect: restore the previous non-empty selection.
    pub fn reselect(&mut self) {
        let ids = self.reselect_candidates();
        if !ids.is_empty() {
            self.select_exact(ids);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::TopMenuAction;
    use stencilcraft_engine::Command;

    #[test]
    fn open_contours_are_detected_in_compound_paths() {
        let mut path = BezPath::new();
        path.move_to((0.0, 0.0));
        path.line_to((1.0, 1.0));
        path.close_path();
        assert!(!has_open_contour(&path));
        path.move_to((3.0, 3.0));
        assert!(!has_open_contour(&path));
        path.line_to((4.0, 4.0));
        assert!(has_open_contour(&path));
        path.close_path();
        assert!(!has_open_contour(&path));
    }

    #[test]
    fn menu_selects_open_paths_without_selecting_hidden_or_closed_shapes() {
        let mut app = StencilApp::new(None);
        app.run_command(Command::ShapeAddRect {
            x: 0.0,
            y: 0.0,
            width: 10.0,
            height: 10.0,
        });
        let mut path = BezPath::new();
        path.move_to((20.0, 20.0));
        path.line_to((30.0, 30.0));
        for _ in 0..2 {
            app.run_command(Command::ShapeAddPath {
                path: path.clone(),
                style: stencilcraft_doc::CutStyle::Cut,
            });
        }
        let ids = app.engine.doc.layers[0].members.clone();
        app.run_command(Command::ShapesSetHidden {
            ids: vec![ids[2]],
            hidden: true,
        });
        let before = app.engine.doc.clone();
        app.handle_menu_action(TopMenuAction::SelectMatching(SelectionMatch::OpenPaths));
        assert_eq!(app.selected_shapes, vec![ids[1]]);
        assert_eq!(app.engine.doc, before);
    }

    #[test]
    fn font_and_text_selection_uses_live_attributes_only() {
        let mut app = StencilApp::new(None);
        app.text_family = stencilcraft_engine::text::SINGLE_LINE_FAMILY.to_string();
        for x in [20.0, 40.0, 60.0] {
            app.begin_text_at(stencilcraft_geom::Point::new(x, 40.0));
            app.text_insert("Hi");
            app.end_text_session();
        }
        let ids: Vec<u64> = app
            .engine
            .doc
            .shapes()
            .filter(|shape| shape.text.is_some())
            .map(|shape| shape.id)
            .collect();
        assert_eq!(ids.len(), 3);
        app.engine
            .doc
            .get_shape_mut(ids[1])
            .unwrap()
            .text
            .as_mut()
            .unwrap()
            .size += 1.0;
        app.run_command(Command::ShapesSetLocked {
            ids: vec![ids[2]],
            locked: true,
        });
        app.set_selection([ids[0]]);
        app.handle_menu_action(TopMenuAction::SelectMatching(
            SelectionMatch::FontFamilyStyleSize,
        ));
        assert_eq!(app.selected_shapes, vec![ids[0]]);
        app.handle_menu_action(TopMenuAction::SelectMatching(SelectionMatch::TextObjects));
        assert_eq!(app.selected_shapes, vec![ids[0], ids[1]]);
    }

    #[test]
    fn same_fill_and_stroke_requires_both_to_match() {
        use stencilcraft_engine::ProductionCommand;
        let mut app = StencilApp::new(None);
        for x in [0.0, 20.0, 40.0, 60.0] {
            app.run_command(Command::ShapeAddRect {
                x,
                y: 0.0,
                width: 10.0,
                height: 10.0,
            });
        }
        let ids = app.engine.doc.layers[0].members.clone();
        // Shape 0 and 1: same fill AND same stroke.
        // Shape 2: same fill, different stroke.
        // Shape 3: different fill, same stroke.
        let set_colors = |app: &mut StencilApp, ids: Vec<u64>, fill: &str, line: &str| {
            app.run_command(Command::Production(ProductionCommand::SetProduction {
                ids,
                operation: None,
                line_color: Some(line.to_string()),
                fill_color: Some(fill.to_string()),
                material: None,
                send: None,
                clear: Vec::new(),
            }));
        };
        set_colors(&mut app, vec![ids[0], ids[1]], "#ff0000", "#0000ff");
        set_colors(&mut app, vec![ids[2]], "#ff0000", "#111111");
        set_colors(&mut app, vec![ids[3]], "#00ff00", "#0000ff");
        app.set_selection([ids[0]]);
        app.handle_menu_action(TopMenuAction::SelectMatching(
            SelectionMatch::SameFillAndStroke,
        ));
        assert_eq!(app.selected_shapes, vec![ids[0], ids[1]]);
    }

    #[test]
    fn same_stroke_weight_matches_hairline_and_explicit_widths() {
        use stencilcraft_engine::ProductionCommand;
        let mut app = StencilApp::new(None);
        for x in [0.0, 20.0, 40.0, 60.0] {
            app.run_command(Command::ShapeAddRect {
                x,
                y: 0.0,
                width: 10.0,
                height: 10.0,
            });
        }
        let ids = app.engine.doc.layers[0].members.clone();
        app.run_command(Command::Production(ProductionCommand::SetStrokeWidth {
            ids: vec![ids[0], ids[2]],
            width_mm: Some(1.5),
        }));
        app.run_command(Command::Production(ProductionCommand::SetStrokeWidth {
            ids: vec![ids[1]],
            width_mm: Some(0.5),
        }));
        // ids[3] remains default hairline (None).
        app.set_selection([ids[0]]);
        app.handle_menu_action(TopMenuAction::SelectMatching(
            SelectionMatch::SameStrokeWeight,
        ));
        assert_eq!(app.selected_shapes, vec![ids[0], ids[2]]);

        app.set_selection([ids[3]]);
        app.handle_menu_action(TopMenuAction::SelectMatching(
            SelectionMatch::SameStrokeWeight,
        ));
        assert_eq!(app.selected_shapes, vec![ids[3]]);
    }

    #[test]
    fn stray_points_selects_isolated_move_points_only() {
        let mut app = StencilApp::new(None);
        app.run_command(Command::ShapeAddRect {
            x: 0.0,
            y: 0.0,
            width: 10.0,
            height: 10.0,
        });
        let mut open = BezPath::new();
        open.move_to((20.0, 20.0));
        open.line_to((30.0, 20.0));
        app.run_command(Command::ShapeAddPath {
            path: open,
            style: stencilcraft_doc::CutStyle::Cut,
        });
        let mut stray = BezPath::new();
        stray.move_to((50.0, 50.0));
        app.run_command(Command::ShapeAddPath {
            path: stray,
            style: stencilcraft_doc::CutStyle::Cut,
        });
        let ids = app.engine.doc.layers[0].members.clone();
        app.handle_menu_action(TopMenuAction::SelectMatching(SelectionMatch::StrayPoints));
        assert_eq!(app.selected_shapes, vec![ids[2]]);
    }

    #[test]
    fn reselect_restores_previous_selection_after_deselect_or_change() {
        let mut app = StencilApp::new(None);
        for x in [0.0, 20.0, 40.0] {
            app.run_command(Command::ShapeAddRect {
                x,
                y: 0.0,
                width: 10.0,
                height: 10.0,
            });
        }
        let ids = app.engine.doc.layers[0].members.clone();
        assert!(!app.can_reselect());

        app.set_selection([ids[0], ids[1]]);
        app.handle_menu_action(TopMenuAction::Deselect);
        assert!(app.selected_shapes.is_empty());
        assert!(app.can_reselect());

        app.handle_menu_action(TopMenuAction::Reselect);
        assert_eq!(app.selected_shapes, vec![ids[0], ids[1]]);

        // Switching to another selection lets Reselect jump back.
        app.set_selection([ids[2]]);
        assert!(app.can_reselect());
        app.handle_menu_action(TopMenuAction::Reselect);
        assert_eq!(app.selected_shapes, vec![ids[0], ids[1]]);
    }

    #[test]
    fn clipping_masks_and_lock_hide_scope_actions_work() {
        use crate::panels::EditAction as E;

        let mut app = StencilApp::new(None);
        for x in [0.0, 4.0, 40.0] {
            app.run_command(Command::ShapeAddRect {
                x,
                y: 0.0,
                width: 10.0,
                height: 10.0,
            });
        }
        let ids = app.engine.doc.layers[0].members.clone();
        // Make a clipping mask from the first two overlapping rectangles.
        app.set_selection([ids[0], ids[1]]);
        app.handle_menu_action(TopMenuAction::ClipMake);
        let mask_id = app.selected_shapes[0];

        app.handle_menu_action(TopMenuAction::Deselect);
        app.handle_menu_action(TopMenuAction::SelectMatching(SelectionMatch::ClippingMasks));
        assert_eq!(app.selected_shapes, vec![mask_id]);

        // Hide Unselected Artwork hides the third rectangle while keeping the selection.
        app.handle_menu_action(TopMenuAction::Edit(E::HideUnselected));
        assert!(app.engine.doc.get_shape(ids[2]).unwrap().hidden);
        assert!(!app.engine.doc.get_shape(mask_id).unwrap().hidden);
        app.handle_menu_action(TopMenuAction::Edit(E::ShowAll));
        assert!(!app.engine.doc.get_shape(ids[2]).unwrap().hidden);

        // Lock All Artwork Above locks shapes stacked above the selection.
        let order = app.engine.doc.layers[0].members.clone();
        app.set_selection([order[0]]);
        app.handle_menu_action(TopMenuAction::Edit(E::LockAbove));
        assert!(!app.engine.doc.get_shape(order[0]).unwrap().locked);
        assert!(app.engine.doc.get_shape(order[1]).unwrap().locked);
        app.handle_menu_action(TopMenuAction::Edit(E::UnlockAll));

        // Lock / Hide Other Layers acts on every layer without selected shapes.
        app.run_command(Command::LayerAdd {
            name: "Second".to_string(),
            operation: None,
        });
        app.set_selection([order[0]]);
        app.handle_menu_action(TopMenuAction::Edit(E::LockOtherLayers));
        assert!(!app.engine.doc.layers[0].locked);
        assert!(app.engine.doc.layers[1].locked);
        app.handle_menu_action(TopMenuAction::Edit(E::HideOtherLayers));
        assert!(app.engine.doc.layers[0].visible);
        assert!(!app.engine.doc.layers[1].visible);
    }
}
