//! Draws egui's output with the game's Direct3D 11 device.
//!
//! The shaders are from egui-directx11 (see `shaders/LICENSE-MIT`).

use std::collections::HashMap;

use egui::epaint::{ImageData, Primitive, Vertex};
use egui::{ClippedPrimitive, TextureId, TexturesDelta};
use windows::core::{s, Error, Interface, Result, BOOL};
use windows::Win32::Foundation::{E_FAIL, RECT};
use windows::Win32::Graphics::Direct3D::*;
use windows::Win32::Graphics::Direct3D11::*;
use windows::Win32::Graphics::Dxgi::Common::*;

const VERTEX_SHADER: &[u8] = include_bytes!("../../shaders/vs_egui.bin");
const PIXEL_SHADER: &[u8] = include_bytes!("../../shaders/ps_egui.bin");

/// egui's vertex with the position in clip space.
#[repr(C)]
#[derive(Clone, Copy)]
struct GpuVertex {
    position: [f32; 2],
    uv: [f32; 2],
    color: [u8; 4],
}

struct Texture {
    texture: ID3D11Texture2D,
    view: ID3D11ShaderResourceView,
}

/// A buffer that is filled again every frame and grows when needed.
struct Stream {
    buffer: Option<ID3D11Buffer>,
    /// In bytes.
    size: usize,
    bind: D3D11_BIND_FLAG,
}

struct Draw {
    texture: TextureId,
    clip: RECT,
    count: u32,
    first_index: u32,
    first_vertex: i32,
}

pub struct Renderer {
    device: ID3D11Device,
    context: ID3D11DeviceContext,
    layout: ID3D11InputLayout,
    vertex_shader: ID3D11VertexShader,
    pixel_shader: ID3D11PixelShader,
    rasterizer: ID3D11RasterizerState,
    sampler: ID3D11SamplerState,
    blend: ID3D11BlendState,
    depth: ID3D11DepthStencilState,
    vertices: Stream,
    indices: Stream,
    textures: HashMap<TextureId, Texture>,
    // Kept to save the allocations.
    vertex_data: Vec<GpuVertex>,
    index_data: Vec<u32>,
    draws: Vec<Draw>,
}

/// Runs a call that hands out its result through a pointer.
fn created<T>(call: impl FnOnce(Option<*mut Option<T>>) -> Result<()>) -> Result<T> {
    let mut object = None;
    call(Some(&mut object))?;
    object.ok_or_else(|| Error::from(E_FAIL))
}

impl Renderer {
    pub fn new(device: &ID3D11Device) -> Result<Self> {
        let element = |name, format, offset| D3D11_INPUT_ELEMENT_DESC {
            SemanticName: name,
            SemanticIndex: 0,
            Format: format,
            InputSlot: 0,
            AlignedByteOffset: offset,
            InputSlotClass: D3D11_INPUT_PER_VERTEX_DATA,
            InstanceDataStepRate: 0,
        };
        let layout = [
            element(s!("POSITION"), DXGI_FORMAT_R32G32_FLOAT, 0),
            element(s!("TEXCOORD"), DXGI_FORMAT_R32G32_FLOAT, 8),
            element(s!("COLOR"), DXGI_FORMAT_R8G8B8A8_UNORM, 16),
        ];
        let rasterizer = D3D11_RASTERIZER_DESC {
            FillMode: D3D11_FILL_SOLID,
            CullMode: D3D11_CULL_NONE,
            ScissorEnable: BOOL(1),
            ..Default::default()
        };
        let sampler = D3D11_SAMPLER_DESC {
            Filter: D3D11_FILTER_MIN_MAG_MIP_LINEAR,
            AddressU: D3D11_TEXTURE_ADDRESS_CLAMP,
            AddressV: D3D11_TEXTURE_ADDRESS_CLAMP,
            AddressW: D3D11_TEXTURE_ADDRESS_CLAMP,
            ComparisonFunc: D3D11_COMPARISON_ALWAYS,
            MaxLOD: f32::MAX,
            ..Default::default()
        };
        // Colors are premultiplied with their alpha.
        let mut blend = D3D11_BLEND_DESC::default();
        blend.RenderTarget[0] = D3D11_RENDER_TARGET_BLEND_DESC {
            BlendEnable: BOOL(1),
            SrcBlend: D3D11_BLEND_ONE,
            DestBlend: D3D11_BLEND_INV_SRC_ALPHA,
            BlendOp: D3D11_BLEND_OP_ADD,
            SrcBlendAlpha: D3D11_BLEND_INV_DEST_ALPHA,
            DestBlendAlpha: D3D11_BLEND_ONE,
            BlendOpAlpha: D3D11_BLEND_OP_ADD,
            RenderTargetWriteMask: D3D11_COLOR_WRITE_ENABLE_ALL.0 as u8,
        };
        let stencil = D3D11_DEPTH_STENCILOP_DESC {
            StencilFailOp: D3D11_STENCIL_OP_KEEP,
            StencilDepthFailOp: D3D11_STENCIL_OP_KEEP,
            StencilPassOp: D3D11_STENCIL_OP_KEEP,
            StencilFunc: D3D11_COMPARISON_ALWAYS,
        };
        let depth = D3D11_DEPTH_STENCIL_DESC {
            DepthEnable: BOOL(0),
            DepthWriteMask: D3D11_DEPTH_WRITE_MASK_ZERO,
            DepthFunc: D3D11_COMPARISON_ALWAYS,
            FrontFace: stencil,
            BackFace: stencil,
            ..Default::default()
        };
        let stream = |bind| Stream { buffer: None, size: 0, bind };
        unsafe {
            Ok(Self {
                context: device.GetImmediateContext()?,
                layout: created(|o| device.CreateInputLayout(&layout, VERTEX_SHADER, o))?,
                vertex_shader: created(|o| device.CreateVertexShader(VERTEX_SHADER, None, o))?,
                pixel_shader: created(|o| device.CreatePixelShader(PIXEL_SHADER, None, o))?,
                rasterizer: created(|o| device.CreateRasterizerState(&rasterizer, o))?,
                sampler: created(|o| device.CreateSamplerState(&sampler, o))?,
                blend: created(|o| device.CreateBlendState(&blend, o))?,
                depth: created(|o| device.CreateDepthStencilState(&depth, o))?,
                vertices: stream(D3D11_BIND_VERTEX_BUFFER),
                indices: stream(D3D11_BIND_INDEX_BUFFER),
                textures: HashMap::new(),
                vertex_data: Vec::new(),
                index_data: Vec::new(),
                draws: Vec::new(),
                device: device.clone(),
            })
        }
    }

    pub fn device(&self) -> &ID3D11Device {
        &self.device
    }

    /// The part of egui's texture changes that has to come before drawing.
    pub fn set_textures(&mut self, delta: &TexturesDelta) -> Result<()> {
        for (id, change) in &delta.set {
            let ImageData::Color(image) = &change.image;
            let [width, height] = image.size.map(|side| side as u32);
            if width == 0 || height == 0 {
                continue;
            }
            let data = image.pixels.as_ptr().cast();
            let pitch = width * 4;
            let Some([x, y]) = change.pos.map(|at| at.map(|v| v as u32)) else {
                let texture = self.create_texture(width, height, data, pitch)?;
                self.textures.insert(*id, texture);
                continue;
            };
            let target = self.textures.get(id).ok_or_else(|| Error::from(E_FAIL))?;
            let area = D3D11_BOX {
                left: x,
                top: y,
                front: 0,
                right: x + width,
                bottom: y + height,
                back: 1,
            };
            unsafe {
                let area = Some(&raw const area);
                self.context.UpdateSubresource(&target.texture, 0, area, data, pitch, 0);
            }
        }
        Ok(())
    }

    pub fn free_textures(&mut self, delta: &TexturesDelta) {
        for id in &delta.free {
            self.textures.remove(id);
        }
    }

    fn create_texture(
        &self,
        width: u32,
        height: u32,
        data: *const std::ffi::c_void,
        pitch: u32,
    ) -> Result<Texture> {
        let desc = D3D11_TEXTURE2D_DESC {
            Width: width,
            Height: height,
            MipLevels: 1,
            ArraySize: 1,
            Format: DXGI_FORMAT_R8G8B8A8_UNORM,
            SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
            Usage: D3D11_USAGE_DEFAULT,
            BindFlags: D3D11_BIND_SHADER_RESOURCE.0 as u32,
            ..Default::default()
        };
        let data = D3D11_SUBRESOURCE_DATA { pSysMem: data, SysMemPitch: pitch, SysMemSlicePitch: 0 };
        let texture = created(|o| unsafe { self.device.CreateTexture2D(&desc, Some(&data), o) })?;
        let view =
            created(|o| unsafe { self.device.CreateShaderResourceView(&texture, None, o) })?;
        Ok(Texture { texture, view })
    }

    /// Draws onto the picture. All state of the game is put back afterwards.
    pub fn draw(
        &mut self,
        target: &ID3D11RenderTargetView,
        size: [u32; 2],
        pixels_per_point: f32,
        primitives: &[ClippedPrimitive],
    ) -> Result<()> {
        self.collect(size, pixels_per_point, primitives);
        if self.draws.is_empty() {
            return Ok(());
        }
        self.vertices.fill(&self.device, &self.context, &self.vertex_data)?;
        self.indices.fill(&self.device, &self.context, &self.index_data)?;
        let context = &self.context;
        let _saved = SavedState::take(context);
        unsafe {
            context.IASetPrimitiveTopology(D3D11_PRIMITIVE_TOPOLOGY_TRIANGLELIST);
            context.IASetInputLayout(&self.layout);
            let stride = size_of::<GpuVertex>() as u32;
            let vertices = Some(&raw const self.vertices.buffer);
            context.IASetVertexBuffers(0, 1, vertices, Some(&stride), Some(&0));
            context.IASetIndexBuffer(self.indices.buffer.as_ref(), DXGI_FORMAT_R32_UINT, 0);
            context.VSSetShader(&self.vertex_shader, None);
            context.HSSetShader(None, None);
            context.DSSetShader(None, None);
            context.GSSetShader(None, None);
            context.PSSetShader(&self.pixel_shader, None);
            context.PSSetSamplers(0, Some(&[Some(self.sampler.clone())]));
            context.RSSetState(&self.rasterizer);
            context.RSSetViewports(Some(&[D3D11_VIEWPORT {
                TopLeftX: 0.0,
                TopLeftY: 0.0,
                Width: size[0] as f32,
                Height: size[1] as f32,
                MinDepth: 0.0,
                MaxDepth: 1.0,
            }]));
            context.OMSetRenderTargets(Some(&[Some(target.clone())]), None);
            context.OMSetBlendState(&self.blend, Some(&[0.0; 4]), u32::MAX);
            context.OMSetDepthStencilState(&self.depth, 0);
            let mut bound = None;
            for draw in &self.draws {
                let Some(texture) = self.textures.get(&draw.texture) else { continue };
                if bound != Some(draw.texture) {
                    context.PSSetShaderResources(0, Some(&[Some(texture.view.clone())]));
                    bound = Some(draw.texture);
                }
                context.RSSetScissorRects(Some(&[draw.clip]));
                context.DrawIndexed(draw.count, draw.first_index, draw.first_vertex);
            }
        }
        Ok(())
    }

    /// Puts all shapes into one vertex and one index list.
    fn collect(&mut self, size: [u32; 2], ppp: f32, primitives: &[ClippedPrimitive]) {
        self.vertex_data.clear();
        self.index_data.clear();
        self.draws.clear();
        let to_clip = [2.0 * ppp / size[0] as f32, 2.0 * ppp / size[1] as f32];
        for ClippedPrimitive { clip_rect, primitive } in primitives {
            let Primitive::Mesh(mesh) = primitive else { continue };
            let limit = |v: f32, max: u32| (v * ppp).round().clamp(0.0, max as f32) as i32;
            let clip = RECT {
                left: limit(clip_rect.min.x, size[0]),
                top: limit(clip_rect.min.y, size[1]),
                right: limit(clip_rect.max.x, size[0]),
                bottom: limit(clip_rect.max.y, size[1]),
            };
            if mesh.indices.is_empty() || clip.left >= clip.right || clip.top >= clip.bottom {
                continue;
            }
            self.draws.push(Draw {
                texture: mesh.texture_id,
                clip,
                count: mesh.indices.len() as u32,
                first_index: self.index_data.len() as u32,
                first_vertex: self.vertex_data.len() as i32,
            });
            self.index_data.extend_from_slice(&mesh.indices);
            self.vertex_data.extend(mesh.vertices.iter().map(|&Vertex { pos, uv, color }| {
                GpuVertex {
                    position: [pos.x * to_clip[0] - 1.0, 1.0 - pos.y * to_clip[1]],
                    uv: [uv.x, uv.y],
                    color: color.to_array(),
                }
            }));
        }
    }
}

impl Stream {
    fn fill<T: Copy>(
        &mut self,
        device: &ID3D11Device,
        context: &ID3D11DeviceContext,
        data: &[T],
    ) -> Result<()> {
        let bytes = size_of_val(data);
        if self.size < bytes {
            let size = bytes.next_power_of_two().max(1 << 16);
            let desc = D3D11_BUFFER_DESC {
                ByteWidth: size as u32,
                Usage: D3D11_USAGE_DYNAMIC,
                BindFlags: self.bind.0 as u32,
                CPUAccessFlags: D3D11_CPU_ACCESS_WRITE.0 as u32,
                ..Default::default()
            };
            self.size = 0;
            self.buffer = Some(created(|o| unsafe { device.CreateBuffer(&desc, None, o) })?);
            self.size = size;
        }
        let buffer = self.buffer.as_ref().ok_or_else(|| Error::from(E_FAIL))?;
        let mut mapped = D3D11_MAPPED_SUBRESOURCE::default();
        unsafe {
            context.Map(buffer, 0, D3D11_MAP_WRITE_DISCARD, 0, Some(&mut mapped))?;
            mapped.pData.cast::<T>().copy_from_nonoverlapping(data.as_ptr(), data.len());
            context.Unmap(buffer, 0);
        }
        Ok(())
    }
}

/// A view of the picture that is about to be shown.
///
/// egui blends in gamma space, so a view that converts colors is avoided. The
/// view must not outlive the frame, or the game could not resize its window.
pub fn target(
    device: &ID3D11Device,
    picture: &ID3D11Texture2D,
) -> Result<(ID3D11RenderTargetView, [u32; 2])> {
    let mut desc = D3D11_TEXTURE2D_DESC::default();
    unsafe { picture.GetDesc(&mut desc) };
    let size = [desc.Width, desc.Height];
    let plain = match desc.Format {
        DXGI_FORMAT_R8G8B8A8_UNORM_SRGB | DXGI_FORMAT_R8G8B8A8_TYPELESS => {
            DXGI_FORMAT_R8G8B8A8_UNORM
        }
        DXGI_FORMAT_B8G8R8A8_UNORM_SRGB | DXGI_FORMAT_B8G8R8A8_TYPELESS => {
            DXGI_FORMAT_B8G8R8A8_UNORM
        }
        format => format,
    };
    let view = D3D11_RENDER_TARGET_VIEW_DESC {
        Format: plain,
        ViewDimension: if desc.SampleDesc.Count > 1 {
            D3D11_RTV_DIMENSION_TEXTURE2DMS
        } else {
            D3D11_RTV_DIMENSION_TEXTURE2D
        },
        ..Default::default()
    };
    let create = |view| created(|o| unsafe { device.CreateRenderTargetView(picture, view, o) });
    Ok((create(Some(&raw const view)).or_else(|_| create(None))?, size))
}

const TARGETS: usize = D3D11_SIMULTANEOUS_RENDER_TARGET_COUNT as usize;
const RECTS: usize =
    D3D11_VIEWPORT_AND_SCISSORRECT_OBJECT_COUNT_PER_PIPELINE as usize;

/// The parts of the pipeline that drawing changes. Dropping it restores them.
struct SavedState<'a> {
    context: &'a ID3D11DeviceContext,
    topology: D3D_PRIMITIVE_TOPOLOGY,
    layout: Option<ID3D11InputLayout>,
    vertices: Option<ID3D11Buffer>,
    stride: u32,
    offset: u32,
    indices: Option<ID3D11Buffer>,
    index_format: DXGI_FORMAT,
    index_offset: u32,
    vertex_shader: Shader<ID3D11VertexShader>,
    hull_shader: Shader<ID3D11HullShader>,
    domain_shader: Shader<ID3D11DomainShader>,
    geometry_shader: Shader<ID3D11GeometryShader>,
    pixel_shader: Shader<ID3D11PixelShader>,
    sampler: [Option<ID3D11SamplerState>; 1],
    resource: [Option<ID3D11ShaderResourceView>; 1],
    rasterizer: Option<ID3D11RasterizerState>,
    viewports: Vec<D3D11_VIEWPORT>,
    scissors: Vec<RECT>,
    targets: [Option<ID3D11RenderTargetView>; TARGETS],
    depth_target: Option<ID3D11DepthStencilView>,
    blend: Option<ID3D11BlendState>,
    blend_factor: [f32; 4],
    sample_mask: u32,
    depth: Option<ID3D11DepthStencilState>,
    stencil_reference: u32,
}

struct Shader<T> {
    shader: Option<T>,
    instances: Vec<Option<ID3D11ClassInstance>>,
}

impl<T> Shader<T> {
    fn take(
        get: impl FnOnce(*mut Option<T>, *mut Option<ID3D11ClassInstance>, *mut u32),
    ) -> Self {
        let mut shader = None;
        let mut instances = vec![None; D3D11_SHADER_MAX_INTERFACES as usize];
        let mut count = instances.len() as u32;
        get(&mut shader, instances.as_mut_ptr(), &mut count);
        instances.truncate(count as usize);
        Self { shader, instances }
    }

    fn instances(&self) -> Option<&[Option<ID3D11ClassInstance>]> {
        (!self.instances.is_empty()).then_some(&self.instances)
    }
}

impl<'a> SavedState<'a> {
    fn take(context: &'a ID3D11DeviceContext) -> Self {
        unsafe {
            let mut layout = None;
            if let Ok(found) = context.IAGetInputLayout() {
                layout = Some(found);
            }
            let (mut vertices, mut stride, mut offset) = (None, 0, 0);
            context.IAGetVertexBuffers(
                0,
                1,
                Some(&mut vertices),
                Some(&mut stride),
                Some(&mut offset),
            );
            let (mut indices, mut index_format, mut index_offset) = (None, DXGI_FORMAT::default(), 0);
            context.IAGetIndexBuffer(
                Some(&mut indices),
                Some(&mut index_format),
                Some(&mut index_offset),
            );
            let mut sampler = [None];
            context.PSGetSamplers(0, Some(&mut sampler));
            let mut resource = [None];
            context.PSGetShaderResources(0, Some(&mut resource));
            let mut viewports = vec![D3D11_VIEWPORT::default(); RECTS];
            let mut count = RECTS as u32;
            context.RSGetViewports(&mut count, Some(viewports.as_mut_ptr()));
            viewports.truncate(count as usize);
            let mut scissors = vec![RECT::default(); RECTS];
            let mut count = RECTS as u32;
            context.RSGetScissorRects(&mut count, Some(scissors.as_mut_ptr()));
            scissors.truncate(count as usize);
            let mut targets = [const { None }; TARGETS];
            let mut depth_target = None;
            context.OMGetRenderTargets(Some(&mut targets), Some(&mut depth_target));
            let (mut blend, mut blend_factor, mut sample_mask) = (None, [0.0; 4], 0);
            context.OMGetBlendState(
                Some(&mut blend),
                Some(&mut blend_factor),
                Some(&mut sample_mask),
            );
            let (mut depth, mut stencil_reference) = (None, 0);
            context.OMGetDepthStencilState(Some(&mut depth), Some(&mut stencil_reference));
            Self {
                context,
                topology: context.IAGetPrimitiveTopology(),
                layout,
                vertices,
                stride,
                offset,
                indices,
                index_format,
                index_offset,
                vertex_shader: Shader::take(|s, i, n| context.VSGetShader(s, Some(i), Some(n))),
                hull_shader: Shader::take(|s, i, n| context.HSGetShader(s, Some(i), Some(n))),
                domain_shader: Shader::take(|s, i, n| context.DSGetShader(s, Some(i), Some(n))),
                geometry_shader: Shader::take(|s, i, n| context.GSGetShader(s, Some(i), Some(n))),
                pixel_shader: Shader::take(|s, i, n| context.PSGetShader(s, Some(i), Some(n))),
                sampler,
                resource,
                rasterizer: context.RSGetState().ok(),
                viewports,
                scissors,
                targets,
                depth_target,
                blend,
                blend_factor,
                sample_mask,
                depth,
                stencil_reference,
            }
        }
    }
}

impl Drop for SavedState<'_> {
    fn drop(&mut self) {
        let context = self.context;
        unsafe {
            context.IASetPrimitiveTopology(self.topology);
            context.IASetInputLayout(self.layout.as_ref());
            let vertices = Some(&raw const self.vertices);
            context.IASetVertexBuffers(0, 1, vertices, Some(&self.stride), Some(&self.offset));
            context.IASetIndexBuffer(self.indices.as_ref(), self.index_format, self.index_offset);
            let shader = &self.vertex_shader;
            context.VSSetShader(shader.shader.as_ref(), shader.instances());
            let shader = &self.hull_shader;
            context.HSSetShader(shader.shader.as_ref(), shader.instances());
            let shader = &self.domain_shader;
            context.DSSetShader(shader.shader.as_ref(), shader.instances());
            let shader = &self.geometry_shader;
            context.GSSetShader(shader.shader.as_ref(), shader.instances());
            let shader = &self.pixel_shader;
            context.PSSetShader(shader.shader.as_ref(), shader.instances());
            context.PSSetSamplers(0, Some(&self.sampler));
            context.RSSetState(self.rasterizer.as_ref());
            context.RSSetViewports(Some(&self.viewports));
            context.RSSetScissorRects(Some(&self.scissors));
            context.OMSetRenderTargets(Some(&self.targets), self.depth_target.as_ref());
            // After the targets: a resource cannot be both at the same time.
            context.PSSetShaderResources(0, Some(&self.resource));
            context.OMSetBlendState(
                self.blend.as_ref(),
                Some(&self.blend_factor),
                self.sample_mask,
            );
            context.OMSetDepthStencilState(self.depth.as_ref(), self.stencil_reference);
        }
    }
}

/// Whether two interfaces belong to the same object.
pub fn same<T: Interface>(a: &T, b: &T) -> bool {
    a.as_raw() == b.as_raw()
}
