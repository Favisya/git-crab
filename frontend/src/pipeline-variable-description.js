export default {
  functional: true,
  props: { markdown: String },
  render: (create, { props }) => create('p', props.markdown),
};
