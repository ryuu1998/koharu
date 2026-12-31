//! An OpenVINO IR graph run by libtorch.
//!
//! The manga fine-tune is published only as graphs compiled for TensorRT and
//! OpenVINO, with no checkpoint: their biases and norms have lost their
//! parameter names, so no module could load them by name. An IR lists the
//! network's operators in execution order beside its weights, so it's run as
//! listed, each operator as the PyTorch one it was exported from.
//! https://docs.openvino.ai/2026/documentation/openvino-ir-format/operation-sets.html

use std::{collections::HashMap, ops::Range, path::Path, str::FromStr};

use anyhow::{Context, Result, bail, ensure};
use koharu_torch::{Device, Kind, Tensor};
use memmap2::Mmap;
use roxmltree::{Document, Node};

#[derive(Debug)]
pub(super) struct Graph {
    constants: Vec<Tensor>,
    parameters: Vec<usize>,
    operations: Vec<Operation>,
    result: Slot,
    values: usize,
}

/// Where an operator reads a tensor.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Slot {
    Constant(usize),
    Value(usize),
}

#[derive(Debug)]
struct Operation {
    operator: Operator,
    inputs: Vec<Slot>,
    /// The value its first output is; a split's others follow it.
    output: usize,
    /// The values no later operator reads.
    spent: Vec<usize>,
}

/// An operator with its attributes and constant arguments. The graphs are
/// traced at one size, so an output's shape is the one the graph declares.
#[derive(Debug)]
enum Operator {
    Add,
    Multiply,
    Relu,
    Silu,
    Sin,
    Cos,
    Cast(Kind),
    Reshape(Vec<i64>),
    Permute(Vec<i64>),
    Softmax(i64),
    Concat(i64),
    Narrow {
        axis: i64,
        start: i64,
        length: i64,
    },
    Split {
        axis: i64,
        parts: i64,
    },
    /// The mean and variance taken out along the last axis.
    Normalize(f64),
    MatMul {
        transpose: [bool; 2],
    },
    Convolution {
        strides: Vec<i64>,
        padding: Vec<i64>,
        /// What's added after each axis beyond `padding`, last axis first.
        after: Vec<i64>,
        dilations: Vec<i64>,
        groups: i64,
    },
    Einsum(String),
    /// Rows of the first input by the second's indices.
    Gather(Vec<i64>),
    /// Dot-product attention, its scores scaled by this.
    Attention(f64),
    Upsample([i64; 2]),
}

/// A constant's type, shape, and place in the weights.
struct Constant {
    kind: String,
    shape: Vec<i64>,
    bytes: Range<usize>,
}

fn list<T: FromStr>(text: &str) -> Result<Vec<T>> {
    text.split(',')
        .map(str::trim)
        .filter(|item| !item.is_empty())
        .map(|item| {
            item.parse()
                .ok()
                .with_context(|| format!("bad item {item:?}"))
        })
        .collect()
}

fn attribute<'a>(node: Node<'a, '_>, name: &str) -> Result<&'a str> {
    node.attribute(name)
        .with_context(|| format!("<{}> has no {name}", node.tag_name().name()))
}

fn child<'a, 'i>(node: Node<'a, 'i>, name: &str) -> Option<Node<'a, 'i>> {
    node.children().find(|child| child.has_tag_name(name))
}

/// The ids and shapes of a layer's ports on one side.
fn ports(layer: Node<'_, '_>, side: &str) -> Result<Vec<(usize, Vec<i64>)>> {
    let Some(side) = child(layer, side) else {
        return Ok(Vec::new());
    };
    side.children()
        .filter(|port| port.has_tag_name("port"))
        .map(|port| {
            let shape = port
                .children()
                .filter(|dim| dim.has_tag_name("dim"))
                .map(|dim| Ok(dim.text().context("an empty <dim>")?.parse()?))
                .collect::<Result<_>>()?;
            Ok((attribute(port, "id")?.parse()?, shape))
        })
        .collect()
}

impl Constant {
    fn read(data: Node<'_, '_>) -> Result<Self> {
        let start: usize = attribute(data, "offset")?.parse()?;
        let size: usize = attribute(data, "size")?.parse()?;
        Ok(Self {
            kind: attribute(data, "element_type")?.to_owned(),
            shape: list(attribute(data, "shape")?)?,
            bytes: start..start + size,
        })
    }

    fn data<'w>(&self, weights: &'w [u8]) -> Result<&'w [u8]> {
        weights
            .get(self.bytes.clone())
            .context("a constant lies past the end of the weights")
    }

    fn integers(&self, weights: &[u8]) -> Result<Vec<i64>> {
        ensure!(self.kind == "i64", "expected integers, got {}", self.kind);
        let (items, _) = self.data(weights)?.as_chunks::<8>();
        Ok(items.iter().map(|item| i64::from_le_bytes(*item)).collect())
    }

    /// It on `device`, in `kind` when it's a weight.
    fn tensor(&self, weights: &[u8], device: Device, kind: Kind) -> Result<Tensor> {
        let (stored, kind) = match self.kind.as_str() {
            "f16" => (Kind::Half, kind),
            "f32" => (Kind::Float, Kind::Float),
            "i64" => (Kind::Int64, Kind::Int64),
            other => bail!("unsupported constant type {other}"),
        };
        Ok(
            Tensor::from_data_size(self.data(weights)?, &self.shape, stored)?
                .to(device)?
                .to_kind(kind)?,
        )
    }
}

impl Graph {
    /// The graph `model` describes, its weights on `device` in `kind`.
    pub(super) fn load(model: &Path, weights: &Path, device: Device, kind: Kind) -> Result<Self> {
        let text = fs_err::read_to_string(model)?;
        let file = fs_err::File::open(weights)?;
        // SAFETY: the store's files aren't changed once they're downloaded.
        let weights = unsafe { Mmap::map(file.file())? };
        let document = Document::parse(&text)?;
        let root = document.root_element();
        ensure!(
            attribute(root, "version")? == "11",
            "not an IR of version 11"
        );

        let mut sources = HashMap::new();
        for edge in child(root, "edges").context("no edges")?.children() {
            if edge.is_element() {
                let end = |layer, port| -> Result<(usize, usize)> {
                    Ok((
                        attribute(edge, layer)?.parse()?,
                        attribute(edge, port)?.parse()?,
                    ))
                };
                sources.insert(end("to-layer", "to-port")?, end("from-layer", "from-port")?);
            }
        }

        let mut graph = Self {
            constants: Vec::new(),
            parameters: Vec::new(),
            operations: Vec::new(),
            result: Slot::Value(0),
            values: 0,
        };
        let mut constants: HashMap<usize, Constant> = HashMap::new();
        let mut slots: HashMap<(usize, usize), Slot> = HashMap::new();
        for layer in child(root, "layers").context("no layers")?.children() {
            if !layer.is_element() {
                continue;
            }
            let id: usize = attribute(layer, "id")?.parse()?;
            let name = attribute(layer, "type")?;
            if name == "Const" {
                let data = child(layer, "data").context("a constant without data")?;
                constants.insert(id, Constant::read(data)?);
                continue;
            }
            // Reshapes take the shape the graph declares instead.
            if name == "ShapeOf" {
                continue;
            }
            let from = ports(layer, "input")?
                .iter()
                .map(|(port, _)| sources.get(&(id, *port)).copied())
                .collect::<Option<Vec<_>>>()
                .with_context(|| format!("layer {id} has an input nothing feeds"))?;
            let outputs = ports(layer, "output")?;
            let argument = |input: usize| -> Result<&Constant> {
                from.get(input)
                    .and_then(|(source, _)| constants.get(source))
                    .with_context(|| format!("{name} {id} has no constant input {input}"))
            };
            let mut slot = |input: usize| -> Result<Slot> {
                let place = *from.get(input).context("a missing input")?;
                if let Some(slot) = slots.get(&place) {
                    return Ok(*slot);
                }
                let constant = constants
                    .get(&place.0)
                    .with_context(|| format!("{name} {id} reads a value not made yet"))?;
                graph
                    .constants
                    .push(constant.tensor(&weights, device, kind)?);
                let slot = Slot::Constant(graph.constants.len() - 1);
                slots.insert(place, slot);
                Ok(slot)
            };
            if name == "Result" {
                graph.result = slot(0)?;
                continue;
            }
            let first = graph.values;
            let shape = outputs
                .first()
                .context("an operator without outputs")?
                .1
                .clone();
            if name == "Parameter" {
                graph.parameters.push(first);
            } else {
                let integers = |input: usize| argument(input)?.integers(&weights);
                let integer = |input: usize| -> Result<i64> {
                    integers(input)?
                        .first()
                        .copied()
                        .context("an empty argument")
                };
                let data = || child(layer, "data").context("an operator without attributes");
                let text = |name: &str| attribute(data()?, name);
                let (operator, inputs) = match name {
                    "Add" => (Operator::Add, 2),
                    "Multiply" => (Operator::Multiply, 2),
                    "ReLU" => (Operator::Relu, 1),
                    "Swish" => (Operator::Silu, 1),
                    "Sin" => (Operator::Sin, 1),
                    "Cos" => (Operator::Cos, 1),
                    "Convert" | "ConvertLike" => {
                        let port = child(layer, "output")
                            .and_then(|output| child(output, "port"))
                            .context("a cast without an output")?;
                        let kind = match attribute(port, "precision")? {
                            "FP16" => kind,
                            "FP32" => Kind::Float,
                            other => bail!("unsupported cast to {other}"),
                        };
                        (Operator::Cast(kind), 1)
                    }
                    "Reshape" | "Unsqueeze" => (Operator::Reshape(shape), 1),
                    "Transpose" => (Operator::Permute(integers(1)?), 1),
                    "SoftMax" => (Operator::Softmax(text("axis")?.parse()?), 1),
                    "Concat" => (Operator::Concat(text("axis")?.parse()?), from.len()),
                    "Slice" => {
                        let (start, axis) = (integer(1)?, integer(4)?);
                        ensure!(start >= 0 && integer(3)? == 1, "unsupported slice");
                        let index = if axis < 0 {
                            axis + shape.len() as i64
                        } else {
                            axis
                        };
                        let length = shape[usize::try_from(index)?];
                        (
                            Operator::Narrow {
                                axis,
                                start,
                                length,
                            },
                            1,
                        )
                    }
                    "Split" => {
                        let axis = integer(1)?;
                        let parts = outputs.len() as i64;
                        (Operator::Split { axis, parts }, 1)
                    }
                    "MVN" => {
                        let axes = integers(1)?;
                        ensure!(
                            (axes == [-1] || axes == [shape.len() as i64 - 1])
                                && text("eps_mode")? == "INSIDE_SQRT"
                                && text("normalize_variance")? == "true",
                            "unsupported normalization over {axes:?}"
                        );
                        (Operator::Normalize(text("eps")?.parse()?), 1)
                    }
                    "MatMul" => {
                        let transpose = [
                            text("transpose_a")? == "true",
                            text("transpose_b")? == "true",
                        ];
                        (Operator::MatMul { transpose }, 2)
                    }
                    "Convolution" | "GroupConvolution" => {
                        let before: Vec<i64> = list(text("pads_begin")?)?;
                        let after: Vec<i64> = list(text("pads_end")?)?;
                        let extra: Vec<_> = before.iter().zip(&after).map(|(b, a)| a - b).collect();
                        ensure!(extra.iter().all(|extra| *extra >= 0), "unsupported padding");
                        let grouped = name == "GroupConvolution";
                        let operator = Operator::Convolution {
                            strides: list(text("strides")?)?,
                            padding: before,
                            after: match extra.iter().any(|extra| *extra > 0) {
                                true => extra.iter().rev().flat_map(|extra| [0, *extra]).collect(),
                                false => Vec::new(),
                            },
                            dilations: list(text("dilations")?)?,
                            groups: if grouped { argument(1)?.shape[0] } else { 1 },
                        };
                        (operator, 2)
                    }
                    "Einsum" => (Operator::Einsum(text("equation")?.to_owned()), 2),
                    "Gather" => {
                        ensure!(integer(2)? == 0, "unsupported gather");
                        (Operator::Gather(shape), 2)
                    }
                    "GatherND" => {
                        // Two leading axes by pairs of indices, as one axis.
                        let across = argument(0)?.shape[1];
                        let (pairs, rest) = argument(1)?.data(&weights)?.as_chunks::<16>();
                        ensure!(rest.is_empty(), "indices that aren't pairs");
                        let rows: Vec<i64> = pairs
                            .iter()
                            .map(|pair| {
                                let (halves, _) = pair.as_chunks::<8>();
                                i64::from_le_bytes(halves[0]) * across
                                    + i64::from_le_bytes(halves[1])
                            })
                            .collect();
                        ensure!(argument(1)?.shape.last() == Some(&2), "unsupported gather");
                        let source = argument(0)?;
                        let mut flat = vec![source.shape[0] * across];
                        flat.extend(&source.shape[2..]);
                        // Both are constants, so what it gathers is one.
                        let gathered = source
                            .tensor(&weights, device, kind)?
                            .reshape(&flat)?
                            .index_select(0, &Tensor::from_slice(&rows)?.to(device)?)?
                            .reshape(&shape)?;
                        graph.constants.push(gathered);
                        let slot = Slot::Constant(graph.constants.len() - 1);
                        slots.insert((id, outputs[0].0), slot);
                        continue;
                    }
                    "ScaledDotProductAttention" => {
                        let scalar = |input: usize| -> Result<f64> {
                            let value = argument(input)?
                                .tensor(&weights, Device::Cpu, Kind::Double)?
                                .reshape([-1])?;
                            let value = Vec::<f64>::try_from(&value)?;
                            ensure!(value.len() == 1, "expected one number");
                            Ok(value[0])
                        };
                        ensure!(
                            text("causal")? == "false" && scalar(3)? == 0.0,
                            "unsupported attention"
                        );
                        (Operator::Attention(scalar(4)?), 3)
                    }
                    "Interpolate" => {
                        ensure!(
                            text("mode")? == "nearest" && text("nearest_mode")? == "floor",
                            "unsupported interpolation"
                        );
                        (Operator::Upsample([shape[2], shape[3]]), 1)
                    }
                    other => bail!("unsupported operator {other}"),
                };
                let inputs = (0..inputs).map(&mut slot).collect::<Result<_>>()?;
                graph.operations.push(Operation {
                    operator,
                    inputs,
                    output: first,
                    spent: Vec::new(),
                });
            }
            for (index, (port, _)) in outputs.iter().enumerate() {
                slots.insert((id, *port), Slot::Value(first + index));
            }
            graph.values += outputs.len();
        }

        let mut read = vec![false; graph.values];
        if let Slot::Value(result) = graph.result {
            read[result] = true;
        }
        for operation in graph.operations.iter_mut().rev() {
            for slot in &operation.inputs {
                if let Slot::Value(value) = *slot
                    && !std::mem::replace(&mut read[value], true)
                {
                    operation.spent.push(value);
                }
            }
        }
        Ok(graph)
    }

    /// The graph's result on `inputs`, in the order it declares them.
    pub(super) fn forward(&self, inputs: &[&Tensor]) -> Result<Tensor> {
        ensure!(
            inputs.len() == self.parameters.len(),
            "the graph takes {} inputs, got {}",
            self.parameters.len(),
            inputs.len()
        );
        let mut values: Vec<Option<Tensor>> = (0..self.values).map(|_| None).collect();
        for (parameter, input) in self.parameters.iter().zip(inputs) {
            values[*parameter] = Some(input.shallow_clone());
        }
        for operation in &self.operations {
            let inputs = operation
                .inputs
                .iter()
                .map(|slot| self.read(&values, *slot))
                .collect::<Result<Vec<_>>>()?;
            let made = operation.operator.apply(&inputs)?;
            for (index, value) in made.into_iter().enumerate() {
                values[operation.output + index] = Some(value);
            }
            for spent in &operation.spent {
                values[*spent] = None;
            }
        }
        Ok(self.read(&values, self.result)?.shallow_clone())
    }

    fn read<'t>(&'t self, values: &'t [Option<Tensor>], slot: Slot) -> Result<&'t Tensor> {
        match slot {
            Slot::Constant(index) => Ok(&self.constants[index]),
            Slot::Value(index) => values[index].as_ref().context("a value read too soon"),
        }
    }
}

impl Operator {
    fn apply(&self, inputs: &[&Tensor]) -> Result<Vec<Tensor>> {
        let input = inputs[0];
        Ok(vec![match self {
            Self::Add => input.add_tensor(inputs[1], 1)?,
            Self::Multiply => input.mul_tensor(inputs[1])?,
            Self::Relu => input.relu()?,
            Self::Silu => input.silu()?,
            Self::Sin => input.sin()?,
            Self::Cos => input.cos()?,
            Self::Cast(kind) => input.to_kind(*kind)?,
            Self::Reshape(shape) => input.reshape(shape)?,
            Self::Permute(order) => input.permute(order)?,
            Self::Softmax(axis) => input.softmax_int(*axis, None)?,
            Self::Concat(axis) => Tensor::cat(inputs, *axis)?,
            Self::Narrow {
                axis,
                start,
                length,
            } => input.narrow(*axis, *start, *length)?,
            Self::Split { axis, parts } => {
                let size = input.size();
                let axis = if *axis < 0 {
                    axis + size.len() as i64
                } else {
                    *axis
                };
                let length = size[usize::try_from(axis)?] / parts;
                return (0..*parts)
                    .map(|part| Ok(input.narrow(axis, part * length, length)?))
                    .collect();
            }
            Self::Normalize(eps) => {
                let last = *input.size().last().context("a scalar to normalize")?;
                Tensor::layer_norm(input, [last], None, None, *eps, true)?
            }
            Self::MatMul { transpose } => {
                let turned = |index: usize| match transpose[index] {
                    true => inputs[index].transpose_int(-2, -1),
                    false => Ok(inputs[index].shallow_clone()),
                };
                turned(0)?.matmul(&turned(1)?)?
            }
            Self::Convolution {
                strides,
                padding,
                after,
                dilations,
                groups,
            } => {
                let mut weight = inputs[1].shallow_clone();
                let mut size = weight.size();
                if size.len() == strides.len() + 3 {
                    // Grouped weights lead with an axis of groups.
                    let groups = size.remove(0);
                    size[0] *= groups;
                    weight = weight.reshape(&size)?;
                }
                let padded = match after.is_empty() {
                    true => input.shallow_clone(),
                    false => input.pad(after, "constant", 0.0)?,
                };
                let unused = vec![0; strides.len()];
                Tensor::convolution(
                    &padded, &weight, None, strides, padding, dilations, false, &unused, *groups,
                )?
            }
            Self::Einsum(equation) => Tensor::einsum(equation, inputs, None::<&[i64]>)?,
            Self::Gather(shape) => input
                .index_select(0, &inputs[1].reshape([-1])?)?
                .reshape(shape)?,
            Self::Attention(scale) => Tensor::scaled_dot_product_attention(
                input, inputs[1], inputs[2], None, 0.0, false, *scale, false,
            )?,
            Self::Upsample(size) => input.upsample_nearest2d(size, None, None)?,
        }])
    }
}
