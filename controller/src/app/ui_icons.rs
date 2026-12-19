//! Small UI symbols drawn with egui geometry, not font glyphs.
//! Default egui fonts do not cover every Unicode dingbat on Windows.
use eframe::egui::{self, Color32, Rect, RichText, Stroke, Ui, Vec2};

#[derive(Clone,Copy)]
pub(super) enum Icon { Grip, Up, Down, Chevron, Dot, Star, Diamond, DiamondOutline, Crosshair, Spark, Cross, External, StarFilled, Refresh, Warning }

pub(super) fn paint(ui:&Ui,rect:Rect,icon:Icon,color:Color32) {
    let center=rect.center();
    let size=rect.width().min(rect.height()).max(0.0);
    if size<1.0{return}
    let p=|x:f32,y:f32|center+egui::vec2(x*size,y*size);
    let stroke=Stroke::new((size*0.105).clamp(1.0,2.0),color);
    let painter=ui.painter();
    match icon {
        Icon::Grip=>{
            for x in [-0.17,0.17] {
                for y in [-0.30,0.0,0.30] {
                    painter.circle_filled(p(x,y),(size*0.075).max(1.0),color);
                }
            }
        }
        Icon::Up|Icon::Down=>{
            let sign=if matches!(icon,Icon::Up){-1.0}else{1.0};
            painter.line_segment([p(0.0,-0.32*sign),p(0.0,0.32*sign)],stroke);
            painter.line_segment([p(-0.27,0.05*sign),p(0.0,0.32*sign)],stroke);
            painter.line_segment([p(0.0,0.32*sign),p(0.27,0.05*sign)],stroke);
        }
        Icon::Chevron=>{
            painter.line_segment([p(-0.30,-0.15),p(0.0,0.18)],stroke);
            painter.line_segment([p(0.0,0.18),p(0.30,-0.15)],stroke);
        }
        Icon::Dot=>{painter.circle_filled(center,size*0.29,color);}
        Icon::Star|Icon::StarFilled=>{
            // The closed outline is a real five-point star, even when a
            // font has no star glyph. No texture or extra font is needed.
            let points=(0..=10).map(|i|{
                let angle=-std::f32::consts::FRAC_PI_2+i as f32*std::f32::consts::PI/5.0;
                let radius=if i%2==0{0.43}else{0.19};
                p(angle.cos()*radius,angle.sin()*radius)
            }).collect::<Vec<_>>();
            if matches!(icon,Icon::StarFilled) {
                for edge in points.windows(2) {
                    painter.add(egui::Shape::convex_polygon(vec![center,edge[0],edge[1]],color,Stroke::NONE));
                }
            }
            painter.add(egui::Shape::line(points,stroke));
        }
        Icon::Diamond|Icon::DiamondOutline=>{
            let points=vec![p(0.0,-0.40),p(0.35,0.0),p(0.0,0.40),p(-0.35,0.0)];
            let fill=if matches!(icon,Icon::Diamond){color}else{Color32::TRANSPARENT};
            painter.add(egui::Shape::convex_polygon(points,fill,stroke));
        }
        Icon::Crosshair=>{
            painter.circle_stroke(center,size*0.28,stroke);
            for (x,y) in [(1.0,0.0),(-1.0,0.0),(0.0,1.0),(0.0,-1.0)] {
                painter.line_segment([p(x*0.22,y*0.22),p(x*0.43,y*0.43)],stroke);
            }
        }
        Icon::Spark=>{
            let points=vec![p(0.0,-0.43),p(0.12,-0.12),p(0.43,0.0),p(0.12,0.12),
                p(0.0,0.43),p(-0.12,0.12),p(-0.43,0.0),p(-0.12,-0.12),p(0.0,-0.43)];
            painter.add(egui::Shape::line(points,stroke));
        }
        Icon::External=>{
            painter.line_segment([p(-0.35,0.35),p(0.35,-0.35)],stroke);
            painter.line_segment([p(-0.03,-0.35),p(0.35,-0.35)],stroke);
            painter.line_segment([p(0.35,-0.35),p(0.35,0.03)],stroke);
        }
        Icon::Refresh=>{
            let points=(0..=20).map(|i|{
                let a=-std::f32::consts::PI/4.0+i as f32*(std::f32::consts::TAU*0.83/20.0);
                p(a.cos()*0.35,a.sin()*0.35)
            }).collect::<Vec<_>>();
            painter.add(egui::Shape::line(points,stroke));
            painter.line_segment([p(0.04,-0.36),p(0.32,-0.26)],stroke);
            painter.line_segment([p(0.32,-0.26),p(0.34,-0.52)],stroke);
        }
        Icon::Warning=>{
            painter.add(egui::Shape::closed_line(
                vec![p(0.0,-0.43),p(0.43,0.36),p(-0.43,0.36)],stroke));
            painter.line_segment([p(0.0,-0.15),p(0.0,0.08)],stroke);
            painter.circle_filled(p(0.0,0.23),(size*0.048).max(0.8),color);
        }
        Icon::Cross=>{
            painter.line_segment([p(-0.28,-0.28),p(0.28,0.28)],stroke);
            painter.line_segment([p(-0.28,0.28),p(0.28,-0.28)],stroke);
        }
    }
}

pub(super) fn show(ui:&mut Ui,icon:Icon,size:f32,color:Color32)->egui::Response {
    let (rect,response)=ui.allocate_exact_size(egui::vec2(size,size),egui::Sense::hover());
    paint(ui,rect,icon,color);
    response
}

pub(super) fn label(ui:&mut Ui,icon:Icon,size:f32,color:Color32,text:RichText)->egui::Response {
    let group=ui.horizontal(|ui|{
        ui.spacing_mut().item_spacing.x=4.0;
        show(ui,icon,size,color);
        ui.label(text)
    });
    group.response.union(group.inner)
}

pub(super) fn button(ui:&mut Ui,icon:Icon,enabled:bool,size:Vec2,icon_size:f32)->egui::Response {
    let response=ui.add_enabled(enabled,egui::Button::new("").min_size(size));
    let color=if enabled {ui.style().interact(&response).fg_stroke.color}
        else {ui.visuals().widgets.noninteractive.fg_stroke.color.linear_multiply(0.40)};
    paint(ui,Rect::from_center_size(response.rect.center(),egui::vec2(icon_size,icon_size)),icon,color);
    response
}
