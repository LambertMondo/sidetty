//! Backend `ratatui` en mémoire pour la fenêtre graphique native.
//!
//! `ratatui::Terminal::draw` diffuse uniquement les cellules modifiées vers ce
//! backend, qui mémorise la grille courante et les cellules sales afin que le
//! moteur de rendu ne repeigne que ce qui a réellement changé.

use std::convert::Infallible;

use ratatui::backend::{Backend, ClearType, WindowSize};
use ratatui::buffer::Cell;
use ratatui::layout::{Position, Size};

pub struct WindowBackend {
    width: u16,
    height: u16,
    pixel_width: u16,
    pixel_height: u16,
    cells: Vec<Cell>,
    dirty: Vec<bool>,
    full_redraw: bool,
    cursor: Position,
    cursor_visible: bool,
}

impl WindowBackend {
    pub fn new(width: u16, height: u16, pixel_width: u16, pixel_height: u16) -> Self {
        let len = width as usize * height as usize;
        Self {
            width,
            height,
            pixel_width,
            pixel_height,
            cells: vec![Cell::default(); len],
            dirty: vec![true; len],
            full_redraw: true,
            cursor: Position::ORIGIN,
            cursor_visible: false,
        }
    }

    pub fn resize(&mut self, width: u16, height: u16, pixel_width: u16, pixel_height: u16) {
        self.pixel_width = pixel_width;
        self.pixel_height = pixel_height;
        if self.width == width && self.height == height {
            self.full_redraw = true;
            return;
        }
        self.width = width;
        self.height = height;
        let len = width as usize * height as usize;
        self.cells = vec![Cell::default(); len];
        self.dirty = vec![true; len];
        self.full_redraw = true;
        self.cursor.x = self.cursor.x.min(width.saturating_sub(1));
        self.cursor.y = self.cursor.y.min(height.saturating_sub(1));
    }

    pub fn cols(&self) -> u16 {
        self.width
    }

    pub fn rows(&self) -> u16 {
        self.height
    }

    pub fn cells(&self) -> &[Cell] {
        &self.cells
    }

    pub fn cell(&self, x: u16, y: u16) -> Option<&Cell> {
        if x < self.width && y < self.height {
            self.cells.get(y as usize * self.width as usize + x as usize)
        } else {
            None
        }
    }

    pub fn cursor_position(&self) -> Position {
        self.cursor
    }

    pub fn cursor_visible(&self) -> bool {
        self.cursor_visible
    }

    pub fn mark_all_dirty(&mut self) {
        self.full_redraw = true;
    }

    pub fn mark_cell_dirty(&mut self, x: u16, y: u16) {
        if x < self.width && y < self.height {
            let idx = y as usize * self.width as usize + x as usize;
            if let Some(slot) = self.dirty.get_mut(idx) {
                *slot = true;
            }
        }
    }

    pub fn is_full_redraw(&self) -> bool {
        self.full_redraw
    }

    pub fn dirty_flags(&self) -> &[bool] {
        &self.dirty
    }

    pub fn clear_dirty(&mut self) {
        self.full_redraw = false;
        self.dirty.fill(false);
    }
}

impl Backend for WindowBackend {
    type Error = Infallible;

    fn draw<'a, I>(&mut self, content: I) -> Result<(), Self::Error>
    where
        I: Iterator<Item = (u16, u16, &'a Cell)>,
    {
        let w = self.width as usize;
        for (x, y, cell) in content {
            if x < self.width && y < self.height {
                let idx = y as usize * w + x as usize;
                self.cells[idx] = cell.clone();
                self.dirty[idx] = true;
            }
        }
        Ok(())
    }

    fn hide_cursor(&mut self) -> Result<(), Self::Error> {
        self.cursor_visible = false;
        Ok(())
    }

    fn show_cursor(&mut self) -> Result<(), Self::Error> {
        self.cursor_visible = true;
        Ok(())
    }

    fn get_cursor_position(&mut self) -> Result<Position, Self::Error> {
        Ok(self.cursor)
    }

    fn set_cursor_position<P: Into<Position>>(&mut self, position: P) -> Result<(), Self::Error> {
        self.cursor = position.into();
        Ok(())
    }

    fn clear(&mut self) -> Result<(), Self::Error> {
        for cell in &mut self.cells {
            cell.reset();
        }
        self.full_redraw = true;
        Ok(())
    }

    fn clear_region(&mut self, clear_type: ClearType) -> Result<(), Self::Error> {
        let w = self.width as usize;
        let len = self.cells.len();
        let cur_idx = (self.cursor.y as usize * w + self.cursor.x as usize).min(len);
        match clear_type {
            ClearType::All => return self.clear(),
            ClearType::AfterCursor => {
                for i in cur_idx..len {
                    self.cells[i].reset();
                    self.dirty[i] = true;
                }
            }
            ClearType::BeforeCursor => {
                let end = (cur_idx + 1).min(len);
                for i in 0..end {
                    self.cells[i].reset();
                    self.dirty[i] = true;
                }
            }
            ClearType::CurrentLine => {
                let start = (self.cursor.y as usize * w).min(len);
                let end = (start + w).min(len);
                for i in start..end {
                    self.cells[i].reset();
                    self.dirty[i] = true;
                }
            }
            ClearType::UntilNewLine => {
                let end = ((self.cursor.y as usize + 1) * w).min(len);
                for i in cur_idx..end {
                    self.cells[i].reset();
                    self.dirty[i] = true;
                }
            }
        }
        Ok(())
    }

    fn size(&self) -> Result<Size, Self::Error> {
        Ok(Size::new(self.width, self.height))
    }

    fn window_size(&mut self) -> Result<WindowSize, Self::Error> {
        Ok(WindowSize {
            columns_rows: Size::new(self.width, self.height),
            pixels: Size::new(self.pixel_width, self.pixel_height),
        })
    }

    fn flush(&mut self) -> Result<(), Self::Error> {
        Ok(())
    }
}
